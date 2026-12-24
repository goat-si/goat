//! [TelegramBotApiClient::live_call]: one progress call that keeps everything the caller needs to tell a refused call
//! from one that may have landed.

use std::time::Duration;

use serde_json::Value;

use super::{ApiEnvelope, TelegramBotApiClient, validate_non_empty_token};
use crate::live_progress::HopError;
use crate::telegram::redact_telegram_error;

impl TelegramBotApiClient {
    /// Answers the message id when the method returns a message.
    pub(crate) async fn live_call(
        &self,
        bot_token: &str,
        method: &'static str,
        payload: &Value,
    ) -> Result<Option<i64>, HopError> {
        let token = validate_non_empty_token(bot_token).map_err(|_| HopError::NotSent(None))?;
        let sent = self
            .client
            .post(self.endpoint(token, method))
            .timeout(self.request_timeout)
            .json(payload)
            .send()
            .await;
        let response = sent.map_err(|err| {
            if err.is_connect() {
                HopError::NotSent(None)
            } else {
                HopError::Unknown
            }
        })?;
        let status = response.status();
        let body = response.text().await.map_err(|_| HopError::Unknown)?;
        let Ok(answer) = serde_json::from_str::<ApiEnvelope<Value>>(&body) else {
            return Err(if status.is_success() {
                HopError::Unknown
            } else {
                HopError::Platform {
                    status: status.as_u16(),
                    detail: String::new(),
                    retry_after: None,
                }
            });
        };
        if answer.ok {
            return Ok(answer.result.and_then(|r| r["message_id"].as_i64()));
        }
        Err(HopError::Platform {
            // The body's code is Telegram's own: a proxy may answer with another status.
            status: answer.error_code.unwrap_or(status.as_u16()),
            detail: redact_telegram_error(answer.description.as_deref().unwrap_or(""), &[token]),
            retry_after: answer
                .parameters
                .and_then(|p| p.retry_after)
                .map(Duration::from_secs),
        })
    }
}
