//! Discord REST v10 passive reader and human-confirmed reply client.

mod protocol;
mod types;

use std::fmt;
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::AUTHORIZATION;
use serde_json::json;

use self::protocol::{
    RawDiscordMessage, RawPostedMessage, build_bot_auth_header, classify_http_error,
    sanitize_error_text,
};

pub use self::types::{
    DISCORD_API_V10_BASE_URL, DISCORD_MAX_FETCH_LIMIT, DISCORD_MAX_MESSAGE_CHARS,
    DISCORD_PASSIVE_TOKEN_SECRET_KEY, DiscordPassiveConfig, DiscordPassiveError,
    DiscordPassiveMessage, DiscordPassiveToken, DiscordPostedMessage, compare_snowflakes,
    validate_snowflake,
};

/// Lightweight, strictly REST-only Discord API v10 client.
///
/// Opens zero Gateway WebSockets and never follows HTTP redirects (preventing credential leakage
/// across origins).
#[derive(Clone)]
pub struct DiscordPassiveClient {
    http: reqwest::Client,
    base_url: String,
    request_timeout: Duration,
}

impl fmt::Debug for DiscordPassiveClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscordPassiveClient")
            .field("base_url", &self.base_url)
            .field("request_timeout", &self.request_timeout)
            .finish()
    }
}

impl DiscordPassiveClient {
    pub fn new() -> Result<Self, DiscordPassiveError> {
        Self::with_config(DiscordPassiveConfig::default())
    }

    pub fn with_base_url(base_url: impl Into<String>) -> Result<Self, DiscordPassiveError> {
        Self::with_config(DiscordPassiveConfig {
            base_url: base_url.into(),
            ..DiscordPassiveConfig::default()
        })
    }

    pub fn with_config(config: DiscordPassiveConfig) -> Result<Self, DiscordPassiveError> {
        let trimmed = config.base_url.trim().trim_end_matches('/').to_owned();
        let parsed =
            url::Url::parse(&trimmed).map_err(|err| DiscordPassiveError::InvalidInput {
                field: "base_url",
                message: format!("must be a valid http(s) URL: {err}"),
            })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(DiscordPassiveError::InvalidInput {
                field: "base_url",
                message: "must use http or https scheme".to_owned(),
            });
        }
        let http = reqwest::Client::builder()
            .connect_timeout(config.connect_timeout)
            .timeout(config.request_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(&config.user_agent)
            .build()
            .map_err(|err| DiscordPassiveError::Ambiguous {
                message: format!("failed to build Discord HTTP client: {err}"),
            })?;
        Ok(Self {
            http,
            base_url: trimmed,
            request_timeout: config.request_timeout,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    async fn execute_request(
        request: reqwest::RequestBuilder,
        token: &str,
        send_err_label: &str,
        read_err_label: &str,
    ) -> Result<(StatusCode, String), DiscordPassiveError> {
        let response = request
            .send()
            .await
            .map_err(|err| DiscordPassiveError::Ambiguous {
                message: sanitize_error_text(&format!("{send_err_label}: {err}"), token),
            })?;

        let status = response.status();
        let headers = response.headers().clone();
        let body = response
            .text()
            .await
            .map_err(|err| DiscordPassiveError::Ambiguous {
                message: sanitize_error_text(&format!("{read_err_label}: {err}"), token),
            })?;

        if !status.is_success() {
            return Err(classify_http_error(status.as_u16(), &headers, &body, token));
        }

        Ok((status, body))
    }

    /// Fetches messages in `channel_id` strictly after `after_snowflake` (when provided), clamping
    /// `limit` to `1..=50` and returning results sorted in ascending numeric snowflake order.
    pub async fn fetch_messages_after(
        &self,
        token: &str,
        channel_id: &str,
        after_snowflake: Option<&str>,
        limit: u8,
    ) -> Result<Vec<DiscordPassiveMessage>, DiscordPassiveError> {
        let auth_header = build_bot_auth_header(token)?;
        let channel_id = validate_snowflake("channel_id", channel_id)?;
        let after = after_snowflake
            .map(|id| validate_snowflake("after_snowflake", id))
            .transpose()?;
        let clamped_limit = limit.clamp(1, DISCORD_MAX_FETCH_LIMIT);

        let mut url = format!(
            "{}/channels/{channel_id}/messages?limit={clamped_limit}",
            self.base_url
        );
        if let Some(after_id) = after {
            url.push_str("&after=");
            url.push_str(after_id);
        }

        let (_, body) = Self::execute_request(
            self.http.get(url).header(AUTHORIZATION, auth_header),
            token,
            "request failed",
            "failed to read response body",
        )
        .await?;

        let raw_messages: Vec<RawDiscordMessage> =
            serde_json::from_str(&body).map_err(|err| DiscordPassiveError::Ambiguous {
                message: sanitize_error_text(
                    &format!("invalid Discord message list JSON: {err}"),
                    token,
                ),
            })?;

        let mut messages: Vec<DiscordPassiveMessage> = raw_messages
            .into_iter()
            .map(|raw| raw.into_passive_message(channel_id))
            .collect();
        messages.sort_by(|a, b| compare_snowflakes(&a.id, &b.id));
        Ok(messages)
    }

    /// Sends a strictly human-confirmed reply to `channel_id` with `allowed_mentions: { parse: [] }`
    /// and optional `message_reference: { message_id }`.
    ///
    /// Never called automatically by passive sweeps. Callers must treat
    /// [`DiscordPassiveError::Ambiguous`] as uncertain delivery and must not auto-retry.
    pub async fn post_confirmed_reply(
        &self,
        token: &str,
        channel_id: &str,
        reply_to_message_id: Option<&str>,
        content: &str,
    ) -> Result<DiscordPostedMessage, DiscordPassiveError> {
        let auth_header = build_bot_auth_header(token)?;
        let channel_id = validate_snowflake("channel_id", channel_id)?;
        let reply_to = reply_to_message_id
            .map(|id| validate_snowflake("reply_to_message_id", id))
            .transpose()?;

        if content.trim().is_empty() {
            return Err(DiscordPassiveError::InvalidInput {
                field: "content",
                message: "must not be empty".to_owned(),
            });
        }
        if content.chars().count() > DISCORD_MAX_MESSAGE_CHARS {
            return Err(DiscordPassiveError::InvalidInput {
                field: "content",
                message: format!("must be at most {DISCORD_MAX_MESSAGE_CHARS} Unicode characters"),
            });
        }

        let mut payload = json!({
            "content": content,
            "allowed_mentions": { "parse": [] },
        });
        if let Some(message_id) = reply_to {
            payload["message_reference"] = json!({ "message_id": message_id });
        }

        let url = format!("{}/channels/{channel_id}/messages", self.base_url);
        let (status, body) = Self::execute_request(
            self.http
                .post(url)
                .header(AUTHORIZATION, auth_header)
                .json(&payload),
            token,
            "post failed",
            "failed to read post response",
        )
        .await?;

        let raw: RawPostedMessage =
            serde_json::from_str(&body).map_err(|err| DiscordPassiveError::Ambiguous {
                message: sanitize_error_text(
                    &format!(
                        "Discord accepted reply (HTTP {}) but returned invalid JSON: {err}",
                        status.as_u16()
                    ),
                    token,
                ),
            })?;

        if raw.id.trim().is_empty() {
            return Err(DiscordPassiveError::Ambiguous {
                message: format!(
                    "Discord accepted reply (HTTP {}) without a message id",
                    status.as_u16()
                ),
            });
        }

        Ok(DiscordPostedMessage {
            id: raw.id,
            channel_id: if raw.channel_id.is_empty() {
                channel_id.to_owned()
            } else {
                raw.channel_id
            },
            timestamp: raw.timestamp,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use axum::extract::{Path, Query, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::get;
    use axum::{Json, Router};
    use reqwest::header::AUTHORIZATION;
    use serde_json::{Value, json};
    use tokio::net::TcpListener;

    use super::{DiscordPassiveError as Err, *};

    const TEST_TOKEN: &str = "MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.super_secret_discord_token_value";

    #[derive(Clone, Default)]
    struct RecordedRequest {
        method: String,
        channel_id: String,
        auth: Option<String>,
        query: HashMap<String, String>,
        body: Option<Value>,
    }

    #[derive(Clone)]
    struct MockReply {
        status: StatusCode,
        headers: Vec<(String, String)>,
        body: String,
    }

    impl MockReply {
        fn json(status: StatusCode, value: Value) -> Self {
            Self {
                status,
                headers: vec![("content-type".into(), "application/json".into())],
                body: value.to_string(),
            }
        }

        fn header(mut self, name: &str, value: &str) -> Self {
            self.headers.push((name.to_owned(), value.to_owned()));
            self
        }
    }

    #[derive(Default)]
    struct MockState {
        recorded: Mutex<Vec<RecordedRequest>>,
        get_replies: Mutex<Vec<MockReply>>,
        post_replies: Mutex<Vec<MockReply>>,
        stall_post: Mutex<bool>,
    }

    fn record_req(
        state: &MockState,
        method: &str,
        channel_id: String,
        headers: &HeaderMap,
        query: HashMap<String, String>,
        body: Option<Value>,
    ) {
        let auth = headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        state.recorded.lock().unwrap().push(RecordedRequest {
            method: method.into(),
            channel_id,
            auth,
            query,
            body,
        });
    }

    fn pop_or(queue: &Mutex<Vec<MockReply>>, fallback: MockReply) -> MockReply {
        let mut q = queue.lock().unwrap();
        if q.is_empty() { fallback } else { q.remove(0) }
    }

    async fn handle_get_messages(
        State(state): State<Arc<MockState>>,
        Path(channel_id): Path<String>,
        Query(query): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> impl IntoResponse {
        record_req(&state, "GET", channel_id, &headers, query, None);
        reply_into_response(pop_or(
            &state.get_replies,
            MockReply::json(StatusCode::OK, json!([])),
        ))
    }

    async fn handle_post_message(
        State(state): State<Arc<MockState>>,
        Path(channel_id): Path<String>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        record_req(
            &state,
            "POST",
            channel_id,
            &headers,
            HashMap::new(),
            Some(body),
        );
        if *state.stall_post.lock().unwrap() {
            std::future::pending::<()>().await;
        }
        reply_into_response(pop_or(
            &state.post_replies,
            MockReply::json(
                StatusCode::OK,
                json!({"id": "999999999999999999", "channel_id": "123456789012345678", "timestamp": "2026-12-12T00:00:00.000000+00:00"}),
            ),
        ))
    }

    fn reply_into_response(reply: MockReply) -> axum::response::Response {
        let mut builder = axum::http::Response::builder().status(reply.status);
        for (name, value) in reply.headers {
            builder = builder.header(name, value);
        }
        builder.body(axum::body::Body::from(reply.body)).unwrap()
    }

    async fn spawn_mock_discord() -> (String, Arc<MockState>, tokio::task::JoinHandle<()>) {
        let state = Arc::new(MockState::default());
        let app = Router::new()
            .route(
                "/channels/{channel_id}/messages",
                get(handle_get_messages).post(handle_post_message),
            )
            .with_state(state.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), state, handle)
    }

    #[tokio::test]
    async fn fetch_sorts_ascending_by_numeric_snowflake_flags_bots_and_forwards_after_and_clamped_limit()
     {
        let (base_url, state, server) = spawn_mock_discord().await;
        state.get_replies.lock().unwrap().push(MockReply::json(
            StatusCode::OK,
            json!([
                {
                    "id": "1000",
                    "channel_id": "555555555555555555",
                    "author": { "id": "202", "username": "ci-bot", "bot": true },
                    "content": "build passed",
                    "timestamp": "2026-12-12T01:02:00Z",
                    "mentions": [{ "id": "303" }]
                },
                {
                    "id": "99",
                    "channel_id": "555555555555555555",
                    "author": { "id": "101", "username": "alice", "bot": false },
                    "content": "first message",
                    "timestamp": "2026-12-12T01:00:00Z",
                    "message_reference": { "message_id": "88" },
                    "mentions": [{ "id": "202" }, { "id": "404" }]
                },
                {
                    "id": "500",
                    "channel_id": "555555555555555555",
                    "author": { "id": "909", "username": "deploy-hook" },
                    "webhook_id": "777777",
                    "content": "release shipped",
                    "timestamp": "2026-12-12T01:01:00Z"
                }
            ]),
        ));
        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();
        let messages = client
            .fetch_messages_after(TEST_TOKEN, "555555555555555555", Some("50"), 200)
            .await
            .unwrap();
        // Numeric ascending snowflake order: 99 < 500 < 1000 (lexical would put "1000" first).
        let ids: Vec<&str> = messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["99", "500", "1000"]);
        assert_eq!(messages[0].author_id, "101");
        assert_eq!(messages[0].author_username, "alice");
        assert!(!messages[0].author_is_bot);
        assert_eq!(messages[0].referenced_message_id.as_deref(), Some("88"));
        assert_eq!(messages[0].mentions_user_ids, vec!["202", "404"]);
        assert!(messages[1].author_is_bot);
        assert!(messages[2].author_is_bot);
        let recorded = state.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].method, "GET");
        assert_eq!(recorded[0].channel_id, "555555555555555555");
        assert_eq!(
            recorded[0].auth.as_deref(),
            Some(format!("Bot {TEST_TOKEN}").as_str())
        );
        assert_eq!(
            recorded[0].query.get("limit").map(String::as_str),
            Some("50")
        );
        assert_eq!(
            recorded[0].query.get("after").map(String::as_str),
            Some("50")
        );
        server.abort();
    }

    #[tokio::test]
    async fn fetch_clamps_zero_limit_to_one_and_omits_after_when_none() {
        let (base_url, state, server) = spawn_mock_discord().await;
        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();
        let messages = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 0)
            .await
            .unwrap();
        assert!(messages.is_empty());
        let recorded = state.recorded.lock().unwrap();
        assert_eq!(
            recorded[0].query.get("limit").map(String::as_str),
            Some("1")
        );
        assert!(!recorded[0].query.contains_key("after"));
        server.abort();
    }

    #[tokio::test]
    async fn fetch_handles_429_rate_limit_from_json_and_header() {
        let (base_url, state, server) = spawn_mock_discord().await;
        {
            let mut q = state.get_replies.lock().unwrap();
            q.push(
                MockReply::json(
                    StatusCode::TOO_MANY_REQUESTS,
                    json!({ "message": "You are being rate limited.", "retry_after": 1.35 }),
                )
                .header("retry-after", "5"),
            );
            q.push(
                MockReply::json(
                    StatusCode::TOO_MANY_REQUESTS,
                    json!({ "message": "slow down" }),
                )
                .header("retry-after", "2.5"),
            );
        }
        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();
        let err_json = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 10)
            .await
            .unwrap_err();
        assert_eq!(
            err_json,
            Err::RateLimited {
                retry_after_ms: 1_350
            }
        );
        let err_header = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 10)
            .await
            .unwrap_err();
        assert_eq!(
            err_header,
            Err::RateLimited {
                retry_after_ms: 2_500
            }
        );
        server.abort();
    }

    #[tokio::test]
    async fn fetch_maps_401_403_and_404_errors() {
        let (base_url, state, server) = spawn_mock_discord().await;
        {
            let mut q = state.get_replies.lock().unwrap();
            q.push(MockReply::json(
                StatusCode::UNAUTHORIZED,
                json!({ "message": "401: Unauthorized" }),
            ));
            q.push(MockReply::json(
                StatusCode::FORBIDDEN,
                json!({ "message": "Missing Access" }),
            ));
            q.push(MockReply::json(
                StatusCode::NOT_FOUND,
                json!({ "message": "Unknown Channel" }),
            ));
        }
        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();
        let err401 = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 10)
            .await
            .unwrap_err();
        assert!(matches!(err401, Err::Unauthorized { status: 401, .. }));
        assert!(err401.is_definite_not_sent());
        let err403 = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 10)
            .await
            .unwrap_err();
        assert!(matches!(err403, Err::Unauthorized { status: 403, .. }));
        let err404 = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 10)
            .await
            .unwrap_err();
        assert!(matches!(err404, Err::NotFound { .. }));
        server.abort();
    }

    #[tokio::test]
    async fn rejects_path_and_query_injection_before_hitting_network() {
        let (base_url, state, server) = spawn_mock_discord().await;
        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();
        for bad_channel in [
            "",
            "../users/@me",
            "12345/pins",
            "12345?limit=1",
            "12345#frag",
            "abc123",
            "123456789012345678901234567890123", // 33 digits
        ] {
            let err = client
                .fetch_messages_after(TEST_TOKEN, bad_channel, None, 10)
                .await
                .unwrap_err();
            assert!(matches!(
                err,
                Err::InvalidInput {
                    field: "channel_id",
                    ..
                }
            ));
            let post_err = client
                .post_confirmed_reply(TEST_TOKEN, bad_channel, None, "hello")
                .await
                .unwrap_err();
            assert!(matches!(
                post_err,
                Err::InvalidInput {
                    field: "channel_id",
                    ..
                }
            ));
        }
        for bad_after in ["", "123&before=1", "../123", "not-a-snowflake"] {
            let err = client
                .fetch_messages_after(TEST_TOKEN, "1234567890", Some(bad_after), 10)
                .await
                .unwrap_err();
            assert!(matches!(
                err,
                Err::InvalidInput {
                    field: "after_snowflake",
                    ..
                }
            ));
        }
        let bad_reply_ref = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", Some("123/evil"), "hello")
            .await
            .unwrap_err();
        assert!(matches!(
            bad_reply_ref,
            Err::InvalidInput {
                field: "reply_to_message_id",
                ..
            }
        ));
        let empty_content = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", None, "   \n  ")
            .await
            .unwrap_err();
        assert!(matches!(
            empty_content,
            Err::InvalidInput {
                field: "content",
                ..
            }
        ));
        let too_long = "a".repeat(DISCORD_MAX_MESSAGE_CHARS + 1);
        let over_limit = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", None, &too_long)
            .await
            .unwrap_err();
        assert!(matches!(
            over_limit,
            Err::InvalidInput {
                field: "content",
                ..
            }
        ));
        assert!(state.recorded.lock().unwrap().is_empty());
        server.abort();
    }

    #[tokio::test]
    async fn post_confirmed_reply_sends_message_reference_and_empty_allowed_mentions() {
        let (base_url, state, server) = spawn_mock_discord().await;
        state.post_replies.lock().unwrap().push(MockReply::json(
            StatusCode::OK,
            json!({"id": "888888888888888888", "channel_id": "123456789012345678", "timestamp": "2026-12-12T02:00:00.000000+00:00"}),
        ));
        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();
        let posted = client
            .post_confirmed_reply(
                TEST_TOKEN,
                "123456789012345678",
                Some("777777777777777777"),
                "@everyone confirmed reply",
            )
            .await
            .unwrap();
        assert_eq!(
            posted,
            DiscordPostedMessage {
                id: "888888888888888888".into(),
                channel_id: "123456789012345678".into(),
                timestamp: "2026-12-12T02:00:00.000000+00:00".into(),
            }
        );
        let recorded = state.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].method, "POST");
        assert_eq!(
            recorded[0].auth.as_deref(),
            Some(format!("Bot {TEST_TOKEN}").as_str())
        );
        let body = recorded[0].body.as_ref().unwrap();
        assert_eq!(body["content"], "@everyone confirmed reply");
        assert_eq!(body["allowed_mentions"], json!({ "parse": [] }));
        assert_eq!(
            body["message_reference"],
            json!({ "message_id": "777777777777777777" })
        );
        server.abort();
    }

    #[tokio::test]
    async fn post_confirmed_reply_distinguishes_4xx_rejected_from_5xx_and_timeout_ambiguous() {
        let (base_url, state, server) = spawn_mock_discord().await;
        {
            let mut q = state.post_replies.lock().unwrap();
            q.push(MockReply::json(
                StatusCode::BAD_REQUEST,
                json!({ "code": 50035, "message": "Invalid Form Body" }),
            ));
            q.push(MockReply::json(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "message": "upstream overloaded" }),
            ));
        }
        let client = DiscordPassiveClient::with_config(DiscordPassiveConfig {
            base_url: base_url.clone(),
            request_timeout: Duration::from_millis(80),
            ..DiscordPassiveConfig::default()
        })
        .unwrap();
        let rejected = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", None, "hello")
            .await
            .unwrap_err();
        assert!(matches!(rejected, Err::Rejected { status: 400, .. }));
        assert!(rejected.is_definite_not_sent() && !rejected.is_ambiguous());
        let server_err = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", None, "hello")
            .await
            .unwrap_err();
        assert!(matches!(server_err, Err::Ambiguous { .. }));
        assert!(server_err.is_ambiguous() && !server_err.is_definite_not_sent());
        // Timeout while request is in flight must also return Ambiguous (never auto-retry).
        *state.stall_post.lock().unwrap() = true;
        let timed_out = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", None, "hello")
            .await
            .unwrap_err();
        assert!(matches!(timed_out, Err::Ambiguous { .. }) && timed_out.is_ambiguous());
        server.abort();
    }

    #[tokio::test]
    async fn post_confirmed_reply_treats_connection_drop_as_ambiguous() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let drop_server = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                drop(stream);
            }
        });
        let client = DiscordPassiveClient::with_base_url(format!("http://{addr}")).unwrap();
        let err = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", None, "hello")
            .await
            .unwrap_err();
        assert!(matches!(err, Err::Ambiguous { .. }) && err.is_ambiguous());
        let _ = drop_server.await;
    }

    #[tokio::test]
    async fn debug_and_error_outputs_never_leak_bot_token() {
        let token = DiscordPassiveToken::new(TEST_TOKEN);
        assert_eq!(format!("{token:?}"), "DiscordPassiveToken([redacted])");
        assert_eq!(format!("{token}"), "[redacted]");
        assert!(token.authorization_header().unwrap().is_sensitive());
        let (base_url, state, server) = spawn_mock_discord().await;
        state.get_replies.lock().unwrap().push(MockReply::json(
            StatusCode::BAD_REQUEST,
            json!({ "message": format!("bad token echoed: Bot {TEST_TOKEN}") }),
        ));
        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();
        assert!(!format!("{client:?}").contains(TEST_TOKEN));
        let err = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 5)
            .await
            .unwrap_err();
        assert!(!format!("{err:?}").contains(TEST_TOKEN));
        assert!(!format!("{err}").contains(TEST_TOKEN));
        server.abort();
    }
}
