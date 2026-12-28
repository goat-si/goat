//! Native Telegram Bot API HTTP client & `getUpdates` long-polling loop.
//!
//! Guarantees:
//! - `redirect::Policy::none()` on every HTTP client
//! - Every error message redacted through [`super::redact_telegram_error`]
//! - Automatic plain-text fallback on HTTP 400 `"can't parse entities"`
//! - Post-write timeouts and HTTP 5xx responses mapped to [`SendMessageOutcome::Ambiguous`]
//! - Direct `getFile` / `sendDocument` / `sendPhoto` strictly restricted to BYOB mode
//! - `run_polling_loop` automatically calls `deleteWebhook`, commits `polling_offset` ONLY AFTER
//!   durable ingestion succeeds, and surfaces `409 Conflict` cleanly

use std::future::Future;
use std::time::Duration;

use goat2_contracts::ChannelConnectionMode;
use reqwest::header::CONTENT_TYPE;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::watch;

use super::album::{AlbumCoalescer, POLL_AGAIN};
use crate::attachments::{MultipartField, MultipartFile, build_multipart_form_data};

pub use super::bot_api_types::*;
use super::format::{
    normalize_message_thread_id, strip_telegram_html_to_plain_text, validate_reply_to_message_id,
};
use super::redact_telegram_error;

#[path = "bot_api_live.rs"]
mod live;

/// Default Telegram Bot API origin.
pub const DEFAULT_TELEGRAM_API_BASE_URL: &str = "https://api.telegram.org";

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_POLLING_TIMEOUT_SECS: u32 = 30;
const ALLOWED_UPDATES: &[&str] = &["message", "callback_query", "managed_bot"];

fn default_none<T>() -> Option<T> {
    None
}

#[derive(Debug, Deserialize)]
struct ApiEnvelope<T> {
    ok: bool,
    #[serde(default = "default_none")]
    result: Option<T>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    error_code: Option<u16>,
    #[serde(default)]
    parameters: Option<ApiResponseParameters>,
}

#[derive(Debug, Deserialize)]
struct ApiResponseParameters {
    #[serde(default)]
    retry_after: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct TelegramFileResponse {
    file_id: String,
    #[serde(default)]
    file_unique_id: Option<String>,
    #[serde(default)]
    file_size: Option<u64>,
    #[serde(default)]
    file_path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SentMessageMinimal {
    message_id: i64,
}

/// Native Telegram Bot API client with configurable base URL (for mock Axum tests).
#[derive(Clone)]
pub struct TelegramBotApiClient {
    base_url: String,
    client: reqwest::Client,
    request_timeout: Duration,
    pub(super) strict_transport: bool,
}

impl Default for TelegramBotApiClient {
    fn default() -> Self {
        Self::new(DEFAULT_TELEGRAM_API_BASE_URL)
    }
}

impl TelegramBotApiClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self::with_timeout(base_url, DEFAULT_REQUEST_TIMEOUT)
    }

    pub fn with_timeout(base_url: impl Into<String>, request_timeout: Duration) -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
            .no_proxy()
            .build();
        let strict_transport = client.is_ok();
        Self {
            strict_transport,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            client: client.unwrap_or_else(|_| reqwest::Client::new()),
            request_timeout,
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn endpoint(&self, bot_token: &str, method: &str) -> String {
        format!("{}/bot{}/{method}", self.base_url, bot_token.trim())
    }

    /// Only fixed Telegram tool methods. Raw URLs and caller headers never enter this path.
    pub(super) async fn tool_post(
        &self,
        token: &str,
        method: &'static str,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, TelegramApiError> {
        let response = self
            .client
            .post(self.endpoint(token, method))
            .timeout(self.request_timeout)
            .json(&body)
            .send()
            .await
            .map_err(|e| network_err(e, token))?;
        if !response.status().is_success() && response.status().as_u16() != 429 {
            return Err(TelegramApiError::Api {
                status_code: response.status().as_u16(),
                description: "Telegram request failed".into(),
            });
        }
        parse_api_response(response, token).await
    }

    /// Calls `getMe` to validate a BYOB bot token live and discover `bot_id` and `username`.
    pub async fn get_me(&self, bot_token: &str) -> Result<TelegramBotIdentity, TelegramApiError> {
        let token = validate_non_empty_token(bot_token)?;
        let resp = self
            .client
            .get(self.endpoint(token, "getMe"))
            .timeout(self.request_timeout)
            .send()
            .await
            .map_err(|e| network_err(e, token))?;
        parse_api_response(resp, token).await
    }

    /// Sends a Bot API 9.6 `KeyboardButtonRequestManagedBot` reply keyboard prompting the user
    /// to create a dedicated managed bot directly inside Telegram.
    pub async fn send_managed_bot_request(
        &self,
        manager_bot_token: &str,
        chat_id: i64,
        text: &str,
        button_text: &str,
        request: &KeyboardButtonRequestManagedBot,
    ) -> SendMessageOutcome {
        let token = match validate_non_empty_token(manager_bot_token) {
            Ok(t) => t,
            Err(e) => return perm_400(e),
        };
        let markup = ReplyKeyboardMarkup {
            keyboard: vec![vec![KeyboardButton {
                text: button_text.to_owned(),
                request_managed_bot: Some(request.clone()),
            }]],
            resize_keyboard: Some(true),
            one_time_keyboard: Some(true),
        };
        let payload = json!({
            "chat_id": chat_id,
            "text": text,
            "reply_markup": markup,
        });
        self.post_mutating_message(token, "sendMessage", &payload)
            .await
    }

    /// Calls Bot API 9.6 `getManagedBotToken` using the manager bot token to retrieve the
    /// newly provisioned managed bot's token. Redacts secrets on every error path.
    pub async fn get_managed_bot_token(
        &self,
        manager_bot_token: &str,
        user_id: i64,
    ) -> Result<String, TelegramApiError> {
        let token = validate_non_empty_token(manager_bot_token)?;
        if user_id <= 0 {
            return Err(TelegramApiError::InvalidRequest(
                "managed bot user_id must be positive".into(),
            ));
        }
        let resp = self
            .client
            .post(self.endpoint(token, "getManagedBotToken"))
            .timeout(self.request_timeout)
            .json(&json!({ "user_id": user_id }))
            .send()
            .await
            .map_err(|e| network_err(e, token))?;
        let managed_token: String = parse_api_response(resp, token).await?;
        let trimmed = managed_token.trim().to_owned();
        if trimmed.is_empty() {
            return Err(TelegramApiError::Api {
                status_code: 502,
                description: "getManagedBotToken returned an empty token".into(),
            });
        }
        Ok(trimmed)
    }

    /// Calls `deleteWebhook` automatically before entering BYOB `getUpdates` long-polling mode.
    pub async fn delete_webhook(
        &self,
        bot_token: &str,
        drop_pending_updates: bool,
    ) -> Result<(), TelegramApiError> {
        let token = validate_non_empty_token(bot_token)?;
        let resp = self
            .client
            .post(self.endpoint(token, "deleteWebhook"))
            .timeout(self.request_timeout)
            .json(&json!({ "drop_pending_updates": drop_pending_updates }))
            .send()
            .await
            .map_err(|e| network_err(e, token))?;
        let _: bool = parse_api_response(resp, token).await?;
        Ok(())
    }

    /// Calls `getUpdates` with explicit `allowed_updates = ["message", "callback_query"]`.
    pub async fn get_updates(
        &self,
        bot_token: &str,
        offset: i64,
        timeout_secs: u32,
    ) -> Result<Vec<TelegramUpdate>, TelegramApiError> {
        let token = validate_non_empty_token(bot_token)?;
        let http_timeout = Duration::from_secs(u64::from(timeout_secs).saturating_add(15))
            .max(self.request_timeout);
        let resp = self
            .client
            .post(self.endpoint(token, "getUpdates"))
            .timeout(http_timeout)
            .json(&json!({
                "offset": offset,
                "timeout": timeout_secs,
                "allowed_updates": ALLOWED_UPDATES,
            }))
            .send()
            .await
            .map_err(|e| network_err(e, token))?;
        parse_api_response(resp, token).await
    }

    /// Sends a message with `parse_mode` (default `"HTML"`). Automatically falls back ONCE to
    /// plain text when Telegram returns HTTP 400 containing `"can't parse entities"`. Maps
    /// post-write timeouts and HTTP 5xx responses to [`SendMessageOutcome::Ambiguous`].
    pub async fn send_message(
        &self,
        bot_token: &str,
        req: &SendMessageRequest,
    ) -> SendMessageOutcome {
        let token = match validate_non_empty_token(bot_token) {
            Ok(t) => t,
            Err(e) => return perm_400(e),
        };
        let reply_to = match validate_reply_to_message_id(req.reply_to_message_id) {
            Ok(v) => v,
            Err(e) => return perm_400(e),
        };
        let thread_id = normalize_message_thread_id(req.message_thread_id);
        let payload = build_send_message_payload(
            req.chat_id,
            &req.text,
            req.parse_mode.as_deref(),
            thread_id,
            reply_to,
            req.reply_markup.as_ref(),
        );
        let first = self
            .post_mutating_message(token, "sendMessage", &payload)
            .await;
        match first {
            SendMessageOutcome::PermanentError {
                status_code: 400,
                ref message,
            } if req.parse_mode.is_some() && is_entity_parse_error(message) => {
                let fallback_text = req
                    .plain_text_fallback
                    .clone()
                    .unwrap_or_else(|| strip_telegram_html_to_plain_text(&req.text));
                let fallback_payload = build_send_message_payload(
                    req.chat_id,
                    &fallback_text,
                    None,
                    thread_id,
                    reply_to,
                    req.reply_markup.as_ref(),
                );
                match self
                    .post_mutating_message(token, "sendMessage", &fallback_payload)
                    .await
                {
                    SendMessageOutcome::Delivered { message_id, .. } => {
                        SendMessageOutcome::Delivered {
                            message_id,
                            fell_back_to_plain_text: true,
                        }
                    }
                    other => other,
                }
            }
            other => other,
        }
    }

    /// Edits an existing message's text with HTTP 400 plain-text fallback and `Ambiguous` mapping.
    pub async fn edit_message_text(
        &self,
        bot_token: &str,
        req: &EditMessageTextRequest,
    ) -> SendMessageOutcome {
        let token = match validate_non_empty_token(bot_token) {
            Ok(t) => t,
            Err(e) => return perm_400(e),
        };
        let payload = build_edit_message_payload(
            req.chat_id,
            req.message_id,
            &req.text,
            req.parse_mode.as_deref(),
            req.reply_markup.as_ref(),
        );
        let first = self
            .post_mutating_message(token, "editMessageText", &payload)
            .await;
        match first {
            SendMessageOutcome::PermanentError {
                status_code: 400,
                ref message,
            } if req.parse_mode.is_some() && is_entity_parse_error(message) => {
                let fallback_text = req
                    .plain_text_fallback
                    .clone()
                    .unwrap_or_else(|| strip_telegram_html_to_plain_text(&req.text));
                let fallback_payload = build_edit_message_payload(
                    req.chat_id,
                    req.message_id,
                    &fallback_text,
                    None,
                    req.reply_markup.as_ref(),
                );
                match self
                    .post_mutating_message(token, "editMessageText", &fallback_payload)
                    .await
                {
                    SendMessageOutcome::Delivered { message_id, .. } => {
                        SendMessageOutcome::Delivered {
                            message_id,
                            fell_back_to_plain_text: true,
                        }
                    }
                    other => other,
                }
            }
            other => other,
        }
    }

    pub async fn delete_message(
        &self,
        bot_token: &str,
        chat_id: i64,
        message_id: i64,
    ) -> Result<(), TelegramApiError> {
        let token = validate_non_empty_token(bot_token)?;
        let resp = self
            .client
            .post(self.endpoint(token, "deleteMessage"))
            .timeout(self.request_timeout)
            .json(&json!({ "chat_id": chat_id, "message_id": message_id }))
            .send()
            .await
            .map_err(|e| network_err(e, token))?;
        let _: bool = parse_api_response(resp, token).await?;
        Ok(())
    }

    /// Sends a typing or upload chat action, omitting `message_thread_id` for General topic (`1`).
    pub async fn send_chat_action(
        &self,
        bot_token: &str,
        chat_id: i64,
        message_thread_id: Option<i64>,
        action: &str,
    ) -> Result<(), TelegramApiError> {
        let token = validate_non_empty_token(bot_token)?;
        let mut body = serde_json::Map::new();
        body.insert("chat_id".into(), json!(chat_id));
        body.insert("action".into(), json!(action));
        if let Some(tid) = normalize_message_thread_id(message_thread_id) {
            body.insert("message_thread_id".into(), json!(tid));
        }
        let resp = self
            .client
            .post(self.endpoint(token, "sendChatAction"))
            .timeout(self.request_timeout)
            .json(&serde_json::Value::Object(body))
            .send()
            .await
            .map_err(|e| network_err(e, token))?;
        let _: bool = parse_api_response(resp, token).await?;
        Ok(())
    }

    pub async fn answer_callback_query(
        &self,
        bot_token: &str,
        callback_query_id: &str,
        text: Option<&str>,
        show_alert: bool,
    ) -> Result<(), TelegramApiError> {
        let token = validate_non_empty_token(bot_token)?;
        let mut body = serde_json::Map::new();
        body.insert("callback_query_id".into(), json!(callback_query_id));
        if let Some(t) = text {
            body.insert("text".into(), json!(t));
        }
        if show_alert {
            body.insert("show_alert".into(), json!(true));
        }
        let resp = self
            .client
            .post(self.endpoint(token, "answerCallbackQuery"))
            .timeout(self.request_timeout)
            .json(&serde_json::Value::Object(body))
            .send()
            .await
            .map_err(|e| network_err(e, token))?;
        let _: bool = parse_api_response(resp, token).await?;
        Ok(())
    }

    /// Resolves a Telegram `file_id` into a direct BYOB download URL
    /// (`{base}/file/bot<USER_TOKEN>/<file_path>`). Strictly forbidden in `OAuthManaged` mode.
    pub async fn get_file(
        &self,
        mode: ChannelConnectionMode,
        bot_token: &str,
        file_id: &str,
    ) -> Result<TelegramResolvedFile, TelegramApiError> {
        if mode != ChannelConnectionMode::Byob {
            return Err(TelegramApiError::ManagedAttachmentUnsupported);
        }
        let token = validate_non_empty_token(bot_token)?;
        let file_id = file_id.trim();
        if file_id.is_empty() {
            return Err(TelegramApiError::InvalidRequest("empty file_id".into()));
        }
        let resp = self
            .client
            .post(self.endpoint(token, "getFile"))
            .timeout(self.request_timeout)
            .json(&json!({ "file_id": file_id }))
            .send()
            .await
            .map_err(|e| network_err(e, token))?;
        let info: TelegramFileResponse = parse_api_response(resp, token).await?;
        let raw_path = info
            .file_path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .ok_or_else(|| TelegramApiError::InvalidRequest("getFile missing file_path".into()))?;
        if raw_path.starts_with('/')
            || raw_path.contains("..")
            || raw_path
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(TelegramApiError::InvalidRequest(
                "unsafe file_path returned by getFile".into(),
            ));
        }
        Ok(TelegramResolvedFile {
            file_id: info.file_id,
            file_unique_id: info.file_unique_id,
            file_size: info.file_size,
            file_path: raw_path.to_owned(),
            download_url: format!("{}/file/bot{token}/{raw_path}", self.base_url),
        })
    }

    pub async fn send_document(
        &self,
        mode: ChannelConnectionMode,
        bot_token: &str,
        req: &SendMediaRequest<'_>,
    ) -> SendMessageOutcome {
        self.send_media(mode, bot_token, "sendDocument", "document", req)
            .await
    }

    pub async fn send_photo(
        &self,
        mode: ChannelConnectionMode,
        bot_token: &str,
        req: &SendMediaRequest<'_>,
    ) -> SendMessageOutcome {
        self.send_media(mode, bot_token, "sendPhoto", "photo", req)
            .await
    }

    /// Runs the BYOB `getUpdates` long-polling loop: calls `deleteWebhook` automatically, commits
    /// `polling_offset = max(offset, update_id + 1)` ONLY AFTER `on_update` succeeds, and handles
    /// `409 Conflict` / `429 retry_after` cleanly. The parts of an album arrive in one call ([TelegramUpdate::album]).
    pub async fn run_polling_loop<F, Fut, C, E>(
        &self,
        bot_token: &str,
        initial_offset: i64,
        timeout_secs: Option<u32>,
        shutdown: watch::Receiver<bool>,
        on_update: F,
        on_commit_offset: C,
    ) -> Result<i64, TelegramApiError>
    where
        F: FnMut(TelegramUpdate) -> Fut,
        Fut: Future<Output = Result<(), E>>,
        C: FnMut(i64) -> Result<(), E>,
        E: std::fmt::Display,
    {
        self.run_polling_loop_with_reconnect(
            bot_token,
            initial_offset,
            timeout_secs,
            shutdown,
            on_update,
            on_commit_offset,
            || {},
        )
        .await
    }

    /// Like run_polling_loop, and calls on_reconnected after the transport
    /// successfully reaches Telegram. The callback also runs after a transient
    /// polling failure once the next poll succeeds.
    #[allow(clippy::too_many_arguments)] // discipline-allow: preserves the existing polling seams while adding one reconnect notifier
    pub async fn run_polling_loop_with_reconnect<F, Fut, C, E, R>(
        &self,
        bot_token: &str,
        initial_offset: i64,
        timeout_secs: Option<u32>,
        mut shutdown: watch::Receiver<bool>,
        mut on_update: F,
        mut on_commit_offset: C,
        mut on_reconnected: R,
    ) -> Result<i64, TelegramApiError>
    where
        F: FnMut(TelegramUpdate) -> Fut,
        Fut: Future<Output = Result<(), E>>,
        C: FnMut(i64) -> Result<(), E>,
        E: std::fmt::Display,
        R: FnMut(),
    {
        let token = validate_non_empty_token(bot_token)?;
        self.delete_webhook(token, false).await?;
        on_reconnected();
        let poll_timeout = timeout_secs.unwrap_or(DEFAULT_POLLING_TIMEOUT_SECS);
        let mut offset = initial_offset.max(0);
        let mut albums = AlbumCoalescer::default();
        let mut recovering = false;

        loop {
            if *shutdown.borrow() {
                return Ok(offset);
            }
            // The parts of an open album are not confirmed: Telegram answers at once and sends them again.
            let open_album = !albums.is_empty();
            let updates = tokio::select! {
                res = async {
                    if open_album {
                        tokio::time::sleep(POLL_AGAIN).await;
                    }
                    let wait = if open_album { 0 } else { poll_timeout };
                    self.get_updates(token, offset, wait).await
                } => res,
                _ = shutdown.wait_for(|v| *v) => return Ok(offset),
            };
            match updates {
                Ok(batch) => {
                    if recovering {
                        on_reconnected();
                        recovering = false;
                    }
                    let now = tokio::time::Instant::now();
                    for update in batch {
                        albums.push(update, now);
                    }
                    while let Some(update) = albums.next(now) {
                        let done = update.update_id;
                        if let Err(err) = on_update(update).await {
                            return Err(TelegramApiError::InvalidRequest(redact_telegram_error(
                                &err.to_string(),
                                &[token],
                            )));
                        }
                        let next_offset = offset.max(albums.offset_after(done));
                        if let Err(err) = on_commit_offset(next_offset) {
                            return Err(TelegramApiError::InvalidRequest(redact_telegram_error(
                                &err.to_string(),
                                &[token],
                            )));
                        }
                        offset = next_offset;
                    }
                }
                Err(TelegramApiError::PollingConflict { description }) => {
                    return Err(TelegramApiError::PollingConflict { description });
                }
                Err(TelegramApiError::RateLimited {
                    retry_after_secs, ..
                }) => {
                    recovering = true;
                    let delay = Duration::from_secs(retry_after_secs.clamp(1, 300));
                    tokio::select! {
                        () = tokio::time::sleep(delay) => {}
                        _ = shutdown.wait_for(|v| *v) => return Ok(offset),
                    }
                }
                Err(err) => {
                    return Err(err);
                }
            }
        }
    }

    async fn send_media(
        &self,
        mode: ChannelConnectionMode,
        bot_token: &str,
        method: &str,
        file_field: &str,
        req: &SendMediaRequest<'_>,
    ) -> SendMessageOutcome {
        if mode != ChannelConnectionMode::Byob {
            return SendMessageOutcome::PermanentError {
                status_code: 403,
                message: TelegramApiError::ManagedAttachmentUnsupported.to_string(),
            };
        }
        let token = match validate_non_empty_token(bot_token) {
            Ok(t) => t,
            Err(e) => return perm_400(e),
        };
        let reply_to = match validate_reply_to_message_id(req.reply_to_message_id) {
            Ok(v) => v,
            Err(e) => return perm_400(e),
        };
        let chat_id_str = req.chat_id.to_string();
        let thread_id_str =
            normalize_message_thread_id(req.message_thread_id).map(|v| v.to_string());
        let reply_to_str = reply_to.map(|v| v.to_string());

        let mut fields = vec![MultipartField {
            name: "chat_id",
            value: &chat_id_str,
        }];
        if let Some(ref tid) = thread_id_str {
            fields.push(MultipartField {
                name: "message_thread_id",
                value: tid,
            });
        }
        if let Some(ref rid) = reply_to_str {
            fields.push(MultipartField {
                name: "reply_to_message_id",
                value: rid,
            });
        }
        if let Some(caption) = req.caption {
            fields.push(MultipartField {
                name: "caption",
                value: caption,
            });
        }
        if let Some(pm) = req.parse_mode {
            fields.push(MultipartField {
                name: "parse_mode",
                value: pm,
            });
        }
        if let Err(err) =
            goat2_host_secrets::check_outbound_upload_bytes(Some(req.filename), req.bytes).and_then(
                |()| {
                    req.caption
                        .map(goat2_host_secrets::check_outbound_upload_text)
                        .unwrap_or(Ok(()))
                },
            )
        {
            return perm_400(err.to_string());
        }

        let files = [MultipartFile {
            field_name: file_field,
            filename: req.filename,
            content_type: req.content_type,
            bytes: req.bytes,
        }];
        let multipart = build_multipart_form_data(&fields, &files);
        let resp = match self
            .client
            .post(self.endpoint(token, method))
            .timeout(self.request_timeout)
            .header(CONTENT_TYPE, multipart.content_type)
            .body(multipart.bytes)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => return classify_send_network_error(e, token),
        };
        classify_send_response(resp, token).await
    }

    async fn post_mutating_message(
        &self,
        bot_token: &str,
        method: &str,
        payload: &serde_json::Value,
    ) -> SendMessageOutcome {
        let resp = match self
            .client
            .post(self.endpoint(bot_token, method))
            .timeout(self.request_timeout)
            .json(payload)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => return classify_send_network_error(e, bot_token),
        };
        classify_send_response(resp, bot_token).await
    }
}

fn perm_400(err: impl std::fmt::Display) -> SendMessageOutcome {
    SendMessageOutcome::PermanentError {
        status_code: 400,
        message: err.to_string(),
    }
}

fn validate_non_empty_token(token: &str) -> Result<&str, TelegramApiError> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err(TelegramApiError::InvalidRequest(
            "missing telegram bot token".into(),
        ));
    }
    Ok(trimmed)
}

fn build_send_message_payload(
    chat_id: i64,
    text: &str,
    parse_mode: Option<&str>,
    message_thread_id: Option<i64>,
    reply_to_message_id: Option<i64>,
    reply_markup: Option<&InlineKeyboardMarkup>,
) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    map.insert("chat_id".into(), json!(chat_id));
    map.insert("text".into(), json!(text));
    if let Some(pm) = parse_mode {
        map.insert("parse_mode".into(), json!(pm));
    }
    if let Some(tid) = message_thread_id {
        map.insert("message_thread_id".into(), json!(tid));
    }
    if let Some(rid) = reply_to_message_id {
        map.insert("reply_to_message_id".into(), json!(rid));
    }
    if let Some(markup) = reply_markup {
        map.insert("reply_markup".into(), json!(markup));
    }
    serde_json::Value::Object(map)
}

fn build_edit_message_payload(
    chat_id: i64,
    message_id: i64,
    text: &str,
    parse_mode: Option<&str>,
    reply_markup: Option<&InlineKeyboardMarkup>,
) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    map.insert("chat_id".into(), json!(chat_id));
    map.insert("message_id".into(), json!(message_id));
    map.insert("text".into(), json!(text));
    if let Some(pm) = parse_mode {
        map.insert("parse_mode".into(), json!(pm));
    }
    if let Some(markup) = reply_markup {
        map.insert("reply_markup".into(), json!(markup));
    }
    serde_json::Value::Object(map)
}

fn is_entity_parse_error(description: &str) -> bool {
    description
        .to_ascii_lowercase()
        .contains("can't parse entities")
}

fn network_err(err: reqwest::Error, token: &str) -> TelegramApiError {
    let safe = redact_telegram_error(&err.without_url().to_string(), &[token]);
    TelegramApiError::Network(safe)
}

fn classify_send_network_error(err: reqwest::Error, token: &str) -> SendMessageOutcome {
    let is_ambiguous = err.is_timeout() || !err.is_connect();
    let safe = redact_telegram_error(&err.without_url().to_string(), &[token]);
    if is_ambiguous {
        SendMessageOutcome::Ambiguous {
            message: format!("ambiguous telegram send outcome: {safe}"),
        }
    } else {
        SendMessageOutcome::RateLimited {
            retry_after_secs: 1,
            message: format!("connect failed before request write: {safe}"),
        }
    }
}

async fn classify_send_response(resp: reqwest::Response, token: &str) -> SendMessageOutcome {
    let status = resp.status().as_u16();
    let body = match resp.text().await {
        Ok(b) => b,
        Err(e) => {
            let safe = redact_telegram_error(&e.without_url().to_string(), &[token]);
            return SendMessageOutcome::Ambiguous {
                message: format!("response body read failed after HTTP {status}: {safe}"),
            };
        }
    };
    if status >= 500 {
        return SendMessageOutcome::Ambiguous {
            message: redact_telegram_error(&format!("telegram HTTP {status}: {body}"), &[token]),
        };
    }
    match serde_json::from_str::<ApiEnvelope<SentMessageMinimal>>(&body) {
        Ok(env) if env.ok => SendMessageOutcome::Delivered {
            message_id: env.result.map_or(0, |m| m.message_id),
            fell_back_to_plain_text: false,
        },
        Ok(env) => {
            let code = env.error_code.unwrap_or(status);
            let desc = redact_telegram_error(
                env.description.as_deref().unwrap_or("telegram API error"),
                &[token],
            );
            if code == 429 || status == 429 {
                let retry_after_secs = env
                    .parameters
                    .and_then(|p| p.retry_after)
                    .unwrap_or(1)
                    .max(1);
                SendMessageOutcome::RateLimited {
                    retry_after_secs,
                    message: desc,
                }
            } else if code >= 500 {
                SendMessageOutcome::Ambiguous { message: desc }
            } else {
                SendMessageOutcome::PermanentError {
                    status_code: code,
                    message: desc,
                }
            }
        }
        Err(_) if (200..300).contains(&status) => SendMessageOutcome::Ambiguous {
            message: format!("malformed 2xx telegram response (HTTP {status})"),
        },
        Err(_) => SendMessageOutcome::PermanentError {
            status_code: status,
            message: redact_telegram_error(&format!("telegram HTTP {status}: {body}"), &[token]),
        },
    }
}

async fn parse_api_response<T: serde::de::DeserializeOwned>(
    resp: reqwest::Response,
    token: &str,
) -> Result<T, TelegramApiError> {
    let status = resp.status().as_u16();
    let body = resp.text().await.map_err(|e| network_err(e, token))?;
    let env: ApiEnvelope<T> = serde_json::from_str(&body).map_err(|_| TelegramApiError::Api {
        status_code: status,
        description: redact_telegram_error(
            &format!("invalid JSON (HTTP {status}): {body}"),
            &[token],
        ),
    })?;
    if env.ok {
        return env.result.ok_or_else(|| TelegramApiError::Api {
            status_code: status,
            description: "telegram response ok=true missing result".into(),
        });
    }
    let code = env.error_code.unwrap_or(status);
    let desc = redact_telegram_error(
        env.description.as_deref().unwrap_or("telegram API error"),
        &[token],
    );
    if code == 409 || status == 409 {
        return Err(TelegramApiError::PollingConflict { description: desc });
    }
    if code == 429 || status == 429 {
        let retry_after_secs = env
            .parameters
            .and_then(|p| p.retry_after)
            .unwrap_or(1)
            .max(1);
        return Err(TelegramApiError::RateLimited {
            retry_after_secs,
            description: desc,
        });
    }
    Err(TelegramApiError::Api {
        status_code: code,
        description: desc,
    })
}
