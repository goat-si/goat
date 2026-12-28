//! Storing a delivery a relay kept while this Hub was offline.
//!
//! Two things differ from a live delivery. It is late, so a signature with a timestamp is checked against the time the
//! relay received it: against the clock of now, every Slack or Standard Webhooks delivery older than a few minutes would
//! be refused, although its sender already has a success. And it may come twice, because an answer can get lost with the
//! connection. Its id stays the same then, and this Hub remembers the ids it stored for longer than a relay may keep a
//! delivery.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use goat2_contracts::public_webhook::{PublicWebhookDelivery, WebhookEdgeAck};
use goat2_host_core::gateway::edge::{handle_edge_delivery, handle_relay_delivery};
use goat2_host_core::gateway::store::GatewayStore;
use goat2_host_core::gateway::webhooks::{WebhookAuthScheme, WebhookIngressGateway};
use goat2_pen_proto::webhook::{MAX_OFFLINE_TTL_SECS, valid_id};

const MINUTE_MS: u64 = 60_000;
/// How far the clocks of the relay and this machine may be apart.
const SKEW_MS: u64 = 5 * MINUTE_MS;
const LONGEST_MS: u64 = MAX_OFFLINE_TTL_SECS as u64 * 1000;
/// How long an id is remembered: past the last moment a relay could send it again.
const REMEMBER_MS: u64 = LONGEST_MS + 12 * SKEW_MS;

type Stored = (WebhookEdgeAck, Option<&'static str>);
const LATER: Stored = (WebhookEdgeAck::Rejected(503), None);

/// Stores kept deliveries, and holds those checked against their arrival to their endpoint's rate limit.
#[derive(Default)]
pub(super) struct KeptDeliveries {
    recent: Mutex<HashMap<String, VecDeque<u64>>>,
}

impl KeptDeliveries {
    /// Blocking.
    pub(super) fn store(
        &self,
        ingress: &WebhookIngressGateway,
        store: &Arc<GatewayStore>,
        mut delivery: PublicWebhookDelivery,
        id: &str,
        now_ms: u64,
    ) -> Stored {
        let webhook = delivery.webhook_id.clone();
        let arrived_ms = delivery.received_at_ms;
        // Only a time a relay can really have received it at: the signature is checked against it.
        let too_old = now_ms.saturating_sub(arrived_ms) > LONGEST_MS + SKEW_MS;
        if !valid_id(id) || too_old || arrived_ms > now_ms + SKEW_MS {
            return (WebhookEdgeAck::Rejected(400), None);
        }
        let route = match store.public_route(&webhook) {
            Ok(Some(route)) => route,
            Ok(None) => return (WebhookEdgeAck::Rejected(404), None),
            Err(_) => return LATER,
        };
        let mark = format!("relay:{id}");
        match store.load_live_replay_nonces_for(&webhook, now_ms) {
            Ok(known) if known.iter().any(|(key, _)| *key == mark) => {
                return (WebhookEdgeAck::Duplicate, None);
            }
            Ok(_) => {}
            Err(_) => return LATER,
        }
        if ingress.sync_endpoint_from_store(&webhook).is_err() {
            return LATER;
        }
        let stored = match ingress.get_scheme(&webhook) {
            Some(
                WebhookAuthScheme::Standard
                | WebhookAuthScheme::Slack
                | WebhookAuthScheme::StandardWebhooks,
            ) => {
                let limit = ingress
                    .get_config(&webhook)
                    .map_or(0, |c| c.rate_limit_per_minute);
                if self.over_limit(&webhook, limit, now_ms) {
                    return (WebhookEdgeAck::Rejected(429), None);
                }
                // A view of its own over the shared store, as the isolated listener has, at the time of arrival.
                let clock = Arc::new(move || arrived_ms);
                match WebhookIngressGateway::with_store(clock, Arc::clone(store)) {
                    Ok(then) => handle_edge_delivery(&then, &delivery, route.hub_epoch),
                    Err(_) => return LATER,
                }
            }
            scheme => {
                // Nothing in a request with only a bearer or URL secret tells a repeat from a new delivery. The id
                // does, committed together with the delivery.
                let names_itself = ["idempotency-key", "x-webhook-id"]
                    .iter()
                    .any(|name| delivery.headers.contains_key(*name));
                if scheme == Some(WebhookAuthScheme::BearerOrPathSecret) && !names_itself {
                    delivery.headers.insert("idempotency-key".into(), id.into());
                }
                handle_relay_delivery(ingress, store, &delivery)
            }
        };
        if stored.0 == WebhookEdgeAck::Stored {
            self.count(&webhook, now_ms);
            let until = now_ms + REMEMBER_MS;
            if let Err(error) = store.record_replay_nonces(&webhook, &[mark], until, now_ms) {
                // The keys of its signature or its id, committed with it, still tell a repeat for hours.
                tracing::warn!(%error, "the id of a kept webhook delivery was not remembered");
            }
        }
        stored
    }

    fn over_limit(&self, webhook: &str, limit: u32, now_ms: u64) -> bool {
        let mut recent = self.recent.lock().unwrap_or_else(|p| p.into_inner());
        recent.retain(|_, times| {
            while times.front().is_some_and(|t| t + MINUTE_MS <= now_ms) {
                times.pop_front();
            }
            !times.is_empty()
        });
        recent
            .get(webhook)
            .is_some_and(|times| times.len() >= limit as usize)
    }

    fn count(&self, webhook: &str, now_ms: u64) {
        let mut recent = self.recent.lock().unwrap_or_else(|p| p.into_inner());
        recent
            .entry(webhook.to_owned())
            .or_default()
            .push_back(now_ms);
    }
}

#[cfg(test)]
#[path = "kept_tests.rs"]
mod tests;
