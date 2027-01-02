use super::manager::StoredTelegramConnection;
use super::tools::{Request, TelegramToolError as Error, TelegramToolRuntime, ToolResult};
use super::tools_scope::Target;
use super::{SendMediaRequest, SendMessageOutcome, SendMessageRequest, TelegramApiError};
use crate::bridge_client::BridgeError;
use crate::channel_tools::read_upload;
use goat2_contracts::{AgentSurfaceErrorCode as Code, ChannelConnectionMode as Mode};
use goat2_host_kit::inline_marks::strip_inline_marks;
use serde_json::{Value, json};
use zeroize::Zeroizing;

impl TelegramToolRuntime<'_> {
    pub(super) fn token(&self, c: &StoredTelegramConnection) -> ToolResult<Zeroizing<String>> {
        let token = self
            .manager
            .load_bot_token(&c.persisted.connection_id)
            .map_err(|_| Error::unavailable())?
            .map(Zeroizing::new)
            .ok_or_else(Error::unavailable)?;
        if !usable_token(&token, c.persisted.bot_id.as_deref())
            || !self.manager.api.strict_transport
        {
            return Err(Error::unavailable());
        }
        Ok(token)
    }

    async fn bridge(
        &self,
        c: &StoredTelegramConnection,
        op: &str,
        args: Value,
    ) -> ToolResult<Value> {
        if c.persisted.mode != Mode::OAuthManaged {
            return Err(Error::denied());
        }
        let config = self
            .manager
            .build_public_config(c)
            .map_err(|_| Error::unavailable())?;
        self.managed
            .call(&config, op, args)
            .await
            .map_err(|e| match e {
                BridgeError::HttpStatus {
                    status: 429,
                    retry_after_secs,
                    ..
                } => limited(retry_after_secs.unwrap_or(1)),
                BridgeError::HttpStatus {
                    status: 400..=499, ..
                } => Error::denied(),
                _ if matches!(op, "send" | "react") => Error::unknown(),
                _ => Error::unavailable(),
            })
    }

    pub(super) async fn verify(&self, c: &StoredTelegramConnection) -> ToolResult<()> {
        (self.bridge(c, "verify", json!({})).await? == true)
            .then_some(())
            .ok_or_else(Error::denied)
    }

    pub(super) async fn execute(
        &self,
        r: &Request<'_>,
        target: Target,
        token: Option<&str>,
    ) -> ToolResult<Value> {
        let raw = if let Some(token) = token {
            self.direct(r, target, token).await?
        } else {
            let mut args = json!({});
            let op = match r.op {
                "send" | "reply" => {
                    if let Some(text) = r.args["text"].as_str() {
                        let cleaned = strip_inline_marks(text);
                        let chat = target.chat.to_string();
                        goat2_host_secrets::scan_outbound_egress(
                            "telegram_tool",
                            &chat,
                            cleaned.as_bytes(),
                        )
                        .map_err(|hold| {
                            Error::new(
                                Code::FailedPrecondition,
                                hold.code,
                                &hold.confirmation_prompt,
                            )
                        })?;
                        args["text"] = json!(cleaned);
                    }
                    if let Some(t) = target.topic {
                        args["messageThreadId"] = json!(t)
                    }
                    if let Some(id) = r.message {
                        args["replyToMessageId"] = json!(id)
                    }
                    "send"
                }
                "react" => {
                    args = json!({"messageId":r.message,"emoji":r.args["emoji"]});
                    if let Some(remove) = r.args.get("remove") {
                        args["remove"] = remove.clone()
                    }
                    "react"
                }
                "chat_info" | "administrators" | "members_count" => r.op,
                _ => return Err(Error::denied()),
            };
            self.bridge(&r.connection, op, args).await?
        };
        project(r.op, target, &raw)
    }

    async fn direct(&self, r: &Request<'_>, target: Target, token: &str) -> ToolResult<Value> {
        let api = self.manager.api();
        let args = r.args;
        let text = |k: &str| args[k].as_str().ok_or_else(Error::denied);
        let outcome = match r.op {
            "send" | "reply" => {
                let cleaned = strip_inline_marks(text("text")?).into_owned();
                let chat = target.chat.to_string();
                goat2_host_secrets::scan_outbound_egress(
                    "telegram_tool",
                    &chat,
                    cleaned.as_bytes(),
                )
                .map_err(|hold| {
                    Error::new(
                        Code::FailedPrecondition,
                        hold.code,
                        &hold.confirmation_prompt,
                    )
                })?;
                api.send_message(
                    token,
                    &SendMessageRequest {
                        chat_id: target.chat,
                        message_thread_id: target.topic,
                        reply_to_message_id: r.message,
                        text: cleaned,
                        parse_mode: None,
                        plain_text_fallback: None,
                        reply_markup: None,
                    },
                )
                .await
            }
            "upload" => {
                let file = read_upload(text("path")?, self.fenced.as_ref()).await;
                let file = file.map_err(|message| {
                    Error::new(Code::FailedPrecondition, "telegram_upload_refused", message)
                })?;
                let caption = args["caption"].as_str().map(strip_inline_marks);
                let chat = target.chat.to_string();
                if let Some(caption) = caption.as_deref() {
                    goat2_host_secrets::scan_outbound_egress(
                        "telegram_tool",
                        &chat,
                        caption.as_bytes(),
                    )
                    .map_err(|hold| {
                        Error::new(
                            Code::FailedPrecondition,
                            hold.code,
                            &hold.confirmation_prompt,
                        )
                    })?;
                }
                goat2_host_secrets::scan_outbound_egress("telegram_tool", &chat, &file.bytes)
                    .map_err(|hold| {
                        Error::new(
                            Code::FailedPrecondition,
                            hold.code,
                            &hold.confirmation_prompt,
                        )
                    })?;
                let req = SendMediaRequest {
                    chat_id: target.chat,
                    message_thread_id: target.topic,
                    reply_to_message_id: None,
                    caption: caption.as_deref(),
                    parse_mode: None,
                    filename: &file.filename,
                    bytes: &file.bytes,
                    content_type: &file.content_type,
                };
                self.current(r)?;
                if args["photo"] == true {
                    api.send_photo(Mode::Byob, token, &req).await
                } else {
                    api.send_document(Mode::Byob, token, &req).await
                }
            }
            _ => {
                let mut body = json!({"chat_id":target.chat});
                let method = match r.op {
                    "chat_info" => "getChat",
                    "administrators" => "getChatAdministrators",
                    "members_count" => "getChatMemberCount",
                    "react" => {
                        body["message_id"] = json!(r.message);
                        body["reaction"] = if args["remove"] == true {
                            json!([])
                        } else {
                            json!([{"type":"emoji","emoji":text("emoji")?}])
                        };
                        "setMessageReaction"
                    }
                    _ => return Err(Error::denied()),
                };
                return api
                    .tool_post(token, method, body)
                    .await
                    .map_err(|e| match e {
                        TelegramApiError::RateLimited {
                            retry_after_secs, ..
                        } => limited(retry_after_secs),
                        TelegramApiError::Api {
                            status_code: 400..=499,
                            ..
                        } => Error::denied(),
                        _ if r.op == "react" => Error::unknown(),
                        _ => Error::unavailable(),
                    });
            }
        };
        match outcome {
            SendMessageOutcome::Delivered { message_id, .. } => {
                Ok(json!({"message_id":message_id}))
            }
            SendMessageOutcome::RateLimited {
                retry_after_secs, ..
            } => Err(limited(retry_after_secs)),
            SendMessageOutcome::PermanentError { .. } => Err(Error::denied()),
            SendMessageOutcome::Ambiguous { .. } => Err(Error::unknown()),
        }
    }
}

pub(super) fn usable_token(token: &str, bot_id: Option<&str>) -> bool {
    token.split_once(':').is_some_and(|(id, secret)| {
        Some(id) == bot_id
            && id.parse::<i64>().is_ok_and(|v| v > 0)
            && !secret.is_empty()
            && secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

fn limited(seconds: u64) -> Error {
    let mut e = Error::new(
        Code::Unavailable,
        "telegram_rate_limited",
        "Telegram rate limited the request.",
    );
    e.retryable = true;
    e.details = Some(json!({"retryAfterMs":seconds.max(1).saturating_mul(1000)}));
    e
}

fn project(op: &str, t: Target, raw: &Value) -> ToolResult<Value> {
    let chat = t.chat.to_string();
    let identity = |v: &Value| json!({"username":v["username"].as_str(),"firstName":v["first_name"].as_str(),"lastName":v["last_name"].as_str()});
    match op {
        "chat_info" if raw["id"].as_i64() == Some(t.chat) || raw["id"].as_str() == Some(&chat) => {
            let mut info = identity(raw);
            info["chatId"] = json!(chat);
            info["type"] = json!(raw["type"].as_str());
            info["title"] = json!(raw["title"].as_str());
            Ok(info)
        }
        "administrators" => {
            let admins = raw
                .as_array()
                .ok_or_else(Error::unavailable)?
                .iter()
                .take(256)
                .map(|a| {
                    let user = &a["user"];
                    let mut item = identity(user);
                    item["userId"] = json!(
                        user["id"]
                            .as_i64()
                            .map(|n| n.to_string())
                            .or_else(|| user["id"].as_str().map(str::to_owned))
                    );
                    item["isBot"] = json!(user["is_bot"].as_bool());
                    item["status"] = json!(a["status"].as_str());
                    item
                })
                .collect::<Vec<_>>();
            Ok(json!({"chatId":chat,"administrators":admins}))
        }
        "members_count" if raw.is_u64() => Ok(json!({"chatId":chat,"count":raw})),
        "react" if raw == true => Ok(json!({"ok":true,"chatId":chat})),
        "send" | "reply" | "upload" if raw["message_id"].as_i64().is_some_and(|id| id > 0) => Ok(
            json!({"ok":true,"chatId":chat,"messageThreadId":t.topic,"messageId":raw["message_id"]}),
        ),
        "react" | "send" | "reply" | "upload" => Err(Error::unknown()),
        _ => Err(Error::unavailable()),
    }
}
