//! Token-free Discord interaction callback and webhook helpers on `DiscordRestClient`.

use reqwest::header::CONTENT_TYPE;
use serde_json::{Value, json};

use crate::attachments::{MultipartField, MultipartFile, build_multipart_form_data};

use super::format::allowed_mentions_none;
use super::rest::{
    DiscordOutboundFile, DiscordRestClient, DiscordRestError, SendOutcome, validate_path_segment,
};

impl DiscordRestClient {
    pub(super) async fn send_interaction_file_impl(
        &self,
        application_id: &str,
        interaction_token: &str,
        content: Option<&str>,
        file: &DiscordOutboundFile,
    ) -> SendOutcome {
        let app_id = match validate_path_segment("application_id", application_id) {
            Ok(id) => id,
            Err(err) => {
                return SendOutcome::Permanent {
                    status: 400,
                    code: None,
                    message: err.to_string(),
                };
            }
        };
        let token = match validate_path_segment("interaction_token", interaction_token) {
            Ok(tok) => tok,
            Err(err) => {
                return SendOutcome::Permanent {
                    status: 400,
                    code: None,
                    message: err.to_string(),
                };
            }
        };

        if let Err(err) =
            goat2_host_secrets::check_outbound_upload_bytes(Some(&file.filename), &file.bytes)
                .and_then(|()| {
                    content
                        .map(goat2_host_secrets::check_outbound_upload_text)
                        .unwrap_or(Ok(()))
                })
        {
            return SendOutcome::Permanent {
                status: 400,
                code: None,
                message: err.to_string(),
            };
        }

        let payload_json = build_file_payload_json(content, None, &file.filename);
        let multipart = build_multipart_form_data(
            &[MultipartField {
                name: "payload_json",
                value: &payload_json,
            }],
            &[MultipartFile {
                field_name: "files[0]",
                filename: &file.filename,
                content_type: &file.content_type,
                bytes: &file.bytes,
            }],
        );

        // Token-free direct upload to Discord's scoped interaction webhook endpoint (zero bot token).
        let route_key = format!("POST /webhooks/{app_id}/interaction");
        self.rate_limiter.acquire(&route_key).await;
        let url = format!("{}/webhooks/{app_id}/{token}", self.base_url);
        let result = self
            .http
            .post(&url)
            .header(CONTENT_TYPE, multipart.content_type)
            .body(multipart.bytes)
            .send()
            .await;
        self.classify_send_response(&route_key, result).await
    }

    pub(super) async fn ack_interaction_deferred_impl(
        &self,
        interaction_id: &str,
        interaction_token: &str,
        ephemeral: bool,
    ) -> Result<(), DiscordRestError> {
        let payload = if ephemeral {
            json!({ "type": 5, "data": { "flags": 64 } })
        } else {
            json!({ "type": 5 })
        };
        self.ack_interaction_impl(interaction_id, interaction_token, payload)
            .await
    }

    pub(super) async fn ack_interaction_impl(
        &self,
        interaction_id: &str,
        interaction_token: &str,
        payload: Value,
    ) -> Result<(), DiscordRestError> {
        let inter_id = validate_path_segment("interaction_id", interaction_id)?;
        let token = validate_path_segment("interaction_token", interaction_token)?;
        let route_key = "POST /interactions/callback".to_owned();
        self.rate_limiter.acquire(&route_key).await;
        let url = format!("{}/interactions/{inter_id}/{token}/callback", self.base_url);
        let resp = self
            .http
            .post(&url)
            .json(&payload)
            .send()
            .await
            .map_err(|err| DiscordRestError::Network(err.without_url().to_string()))?;
        self.handle_empty_response(&route_key, resp).await
    }

    pub(super) async fn edit_interaction_original_impl(
        &self,
        application_id: &str,
        interaction_token: &str,
        content: &str,
    ) -> SendOutcome {
        let app_id = match validate_path_segment("application_id", application_id) {
            Ok(id) => id,
            Err(err) => {
                return SendOutcome::Permanent {
                    status: 400,
                    code: None,
                    message: err.to_string(),
                };
            }
        };
        let token = match validate_path_segment("interaction_token", interaction_token) {
            Ok(tok) => tok,
            Err(err) => {
                return SendOutcome::Permanent {
                    status: 400,
                    code: None,
                    message: err.to_string(),
                };
            }
        };
        let payload = json!({
            "content": content,
            "allowed_mentions": allowed_mentions_none(),
            // Discord keeps the Stop button of a progress message otherwise.
            "components": [],
        });
        let route_key = format!("PATCH /webhooks/{app_id}/interaction/@original");
        self.rate_limiter.acquire(&route_key).await;
        let url = format!(
            "{}/webhooks/{app_id}/{token}/messages/@original",
            self.base_url
        );
        let result = self.http.patch(&url).json(&payload).send().await;
        self.classify_send_response(&route_key, result).await
    }

    pub(super) async fn send_interaction_followup_impl(
        &self,
        application_id: &str,
        interaction_token: &str,
        content: &str,
        ephemeral: bool,
    ) -> SendOutcome {
        let app_id = match validate_path_segment("application_id", application_id) {
            Ok(id) => id,
            Err(err) => {
                return SendOutcome::Permanent {
                    status: 400,
                    code: None,
                    message: err.to_string(),
                };
            }
        };
        let token = match validate_path_segment("interaction_token", interaction_token) {
            Ok(tok) => tok,
            Err(err) => {
                return SendOutcome::Permanent {
                    status: 400,
                    code: None,
                    message: err.to_string(),
                };
            }
        };
        let mut payload = json!({
            "content": content,
            "allowed_mentions": allowed_mentions_none(),
        });
        if ephemeral {
            payload["flags"] = json!(64);
        }
        let route_key = format!("POST /webhooks/{app_id}/interaction");
        self.rate_limiter.acquire(&route_key).await;
        let url = format!("{}/webhooks/{app_id}/{token}", self.base_url);
        let result = self.http.post(&url).json(&payload).send().await;
        self.classify_send_response(&route_key, result).await
    }
}

pub(super) fn build_file_payload_json(
    content: Option<&str>,
    reply_to_message_id: Option<&str>,
    filename: &str,
) -> String {
    let mut obj = json!({
        "allowed_mentions": allowed_mentions_none(),
        "attachments": [{ "id": 0, "filename": filename }],
    });
    if let Some(text) = content.filter(|t| !t.is_empty()) {
        obj["content"] = Value::String(text.to_owned());
    }
    if let Some(reply_id) = reply_to_message_id.map(str::trim).filter(|s| !s.is_empty()) {
        obj["message_reference"] = json!({
            "message_id": reply_id,
            "fail_if_not_exists": false,
        });
    }
    obj.to_string()
}
