//! Token-free Discord interaction callback and webhook helpers on `DiscordRestClient`.

use serde_json::json;

use super::format::allowed_mentions_none;
use super::rest::{DiscordRestClient, DiscordRestError, SendOutcome, validate_path_segment};

impl DiscordRestClient {
    pub(super) async fn ack_interaction_deferred_impl(
        &self,
        interaction_id: &str,
        interaction_token: &str,
        ephemeral: bool,
    ) -> Result<(), DiscordRestError> {
        let inter_id = validate_path_segment("interaction_id", interaction_id)?;
        let token = validate_path_segment("interaction_token", interaction_token)?;
        let payload = if ephemeral {
            json!({ "type": 5, "data": { "flags": 64 } })
        } else {
            json!({ "type": 5 })
        };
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
