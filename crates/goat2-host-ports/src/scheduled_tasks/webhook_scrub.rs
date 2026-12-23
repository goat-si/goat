//! Takes a webhook's own credentials out of a delivery before anything reads it.
//!
//! A sender can repeat the address it was given: GitHub's ping carries `hook.config.url`, token included. The
//! body reaches prompts, posts, the classifier, filters and the stored request, so it is cleaned once, at intake,
//! and none of them has to remember it. Signing secrets register themselves as live secrets while they are
//! loaded ([goat2_host_gateway::gateway::webhooks::WebhookSecret]); the token and the public address are added
//! here for the time of the scrub.

use goat2_host_gateway::gateway::store::PendingWebhook;
use goat2_host_gateway::gateway::webhooks::REDACTED_WEBHOOK_CREDENTIAL;
use goat2_secret_redaction::live::{
    LiveSecretGroup, find_first_live_secret_offset, redact_live_values,
    register_live_secret_variants,
};

use super::{ScheduledTaskService, TaskRecord, WebhookDeliveryView};

/// The shortest part of an address taken for a credential. Tokens and URL secrets are longer.
const MIN_CREDENTIAL_CHARS: usize = 16;

/// The parts of an address that let someone in, registered in every form a sender may write them.
fn register_address(address: &str) -> Vec<LiveSecretGroup> {
    let path = address.split_once("://").map_or(address, |(_, rest)| {
        rest.split_once('/').map_or("", |(_, path)| path)
    });
    path.split(['/', '?', '&', '='])
        .filter(|part| part.len() >= MIN_CREDENTIAL_CHARS)
        .filter_map(register_live_secret_variants)
        .collect()
}

/// The delivery without any live secret in its path, query, headers or body.
fn scrub(delivery: &PendingWebhook) -> PendingWebhook {
    let clean = |text: &str| redact_live_values(text, REDACTED_WEBHOOK_CREDENTIAL);
    let mut out = delivery.clone();
    out.path = clean(&delivery.path);
    out.query = clean(&delivery.query);
    for value in out.headers.values_mut() {
        *value = clean(value);
    }
    // A body without one is kept byte for byte.
    if find_first_live_secret_offset(&delivery.body).is_some() {
        out.body = clean(&String::from_utf8_lossy(&delivery.body)).into_bytes();
    }
    out
}

impl ScheduledTaskService {
    /// `delivery` as every later step may see it. `task` is the routine it came for, if there is one.
    pub fn scrub_delivery(
        &self,
        task: Option<&TaskRecord>,
        delivery: &PendingWebhook,
    ) -> PendingWebhook {
        let mut held: Vec<LiveSecretGroup> = Vec::new();
        if let Some(task) = task {
            held.extend(
                task.webhook_token
                    .as_deref()
                    .and_then(register_live_secret_variants),
            );
            if let Some(address) = self.public_webhook_address(task) {
                held.extend(register_address(&address));
            }
        }
        scrub(delivery)
    }
}

impl WebhookDeliveryView {
    /// The delivery as an agent reads it. The classifier's reason is a model's text about what an outside
    /// sender wrote, so the agent gets a fixed one; the person sees the reason in Settings.
    pub fn for_agent(mut self) -> Self {
        if self.outcome == "filtered" && self.error.is_some() {
            self.error = Some("filtered_by_semantic_filter".to_owned());
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "tok+EN/with_all=forms-0123456789";
    const RELAY: &str =
        "https://hooks.example.com/whpub_abcdefghijklmnopqrstuvwxyz/url~secret~0123456789";

    fn ping(body: &str) -> PendingWebhook {
        PendingWebhook {
            delivery_id: "d".into(),
            webhook_id: "sched_1".into(),
            body: body.as_bytes().to_vec(),
            headers: [(
                "x-forwarded-uri".to_owned(),
                format!("/v1/hooks/sched_1/{TOKEN}"),
            )]
            .into(),
            path: "/v1/hooks/sched_1".into(),
            query: "from=ping".into(),
            received_at_ms: 0,
        }
    }

    #[test]
    fn a_repeated_address_loses_its_token_in_all_three_forms() {
        let _live = register_live_secret_variants(TOKEN).unwrap();
        let url: String = url::form_urlencoded::byte_serialize(TOKEN.as_bytes()).collect();
        let body = serde_json::json!({
            "hook": { "config": { "url": format!("https://h/v1/hooks/sched_1/{TOKEN}") } },
            "next": format!("https://h/?to={url}"),
            "issue": { "key": "GOAT-7" }
        })
        .to_string();
        let clean = scrub(&ping(&body));
        let seen = format!(
            "{}{:?}",
            String::from_utf8(clean.body.clone()).unwrap(),
            clean.headers
        );
        assert!(!seen.contains(TOKEN) && !seen.contains(&url), "{seen}");
        let kept: serde_json::Value = serde_json::from_slice(&clean.body).unwrap();
        assert_eq!(kept["issue"]["key"], "GOAT-7", "ordinary fields stay");
    }

    #[test]
    fn a_signed_routines_public_address_is_removed_too() {
        let _live = register_address(RELAY);
        let clean = scrub(&ping(&format!("{{\"url\":\"{RELAY}\"}}")));
        let body = String::from_utf8(clean.body).unwrap();
        assert!(
            !body.contains("whpub_abc") && !body.contains("url~secret"),
            "{body}"
        );
        assert!(body.contains("hooks.example.com"));
    }

    #[test]
    fn a_body_without_a_secret_is_kept_byte_for_byte() {
        let mut delivery = ping("");
        delivery.body = vec![0xff, 0x00, 0x41];
        assert_eq!(scrub(&delivery).body, delivery.body);
    }
}
