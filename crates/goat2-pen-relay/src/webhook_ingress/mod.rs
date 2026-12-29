//! The optional webhook listener (B-02) serves only `GET /healthz` and `POST /v1/hooks/{opaque_token}`
//! with optional `/{url_secret}`. [`RouteTable`] checks Hub epoch, entitlement and custom Host. Use the TCP
//! peer address, never forwarded headers. Reject internal, duplicate or non-ASCII headers (400) and enforce
//! the body cap on both Content-Length and streamed bytes (413). Live deliveries await durable SQLite commit.
//!
//! | outcome | answer |
//! |---|---|
//! | committed | `200` |
//! | already committed (replay window, incl. 72h) | `409` |
//! | Hub offline, route keeps deliveries ([OfflineConfig]) | `200` or `202` once sealed on disk, `429`/`503` when full |
//! | Hub offline, pinned webhook | `503 hub_webhook_pinned_offline`, `Retry-After: 5` |
//! | Hub offline / moving (`Migrating`) / outbox full | `503`, `Retry-After: 5` |
//! | uplink live, no commit within `store_deadline` (default 5 s, 2-10 s) | `504 {"error":"hub_store_timeout","retryable":true}` |
//!
//! [PenHubUplink] carries route changes and raw deliveries. HMAC secrets stay on the Hub. Bearer routes
//! default to host-terminated TLS. Drop Authorization unless `hosted_relay_bearer_opt_in` is set.

mod durable;
mod edge;
pub(crate) mod link;
mod offline;
mod registry;
mod service;
mod uplink;

use goat2_pen_proto::webhook as wire;

pub use edge::{
    DEFAULT_BODY_READ_TIMEOUT, DEFAULT_STORE_DEADLINE, HEALTHZ_BODY, HubUplink, IngressLimits,
    IngressSettings, MAX_STORE_DEADLINE, MIN_STORE_DEADLINE, UplinkClosed, UplinkState,
    WebhookIngress, ack_response,
};
pub use link::HubReply;
pub use offline::OfflineConfig;
pub use registry::{BindingView, Caller, PreviousToken, Route, RouteState, RouteTable};
pub(crate) use service::WebhookService;
pub use service::{MAX_CONNECTIONS, MAX_CONNECTIONS_PER_SOURCE, WebhookListenerConfig};
pub use uplink::PenHubUplink;
pub use wire::{
    AckReason, BindUpdate, DEFAULT_MAX_BODY_BYTES, Delivery, EdgeAck, LeaseRevoked, MAX_BODY_BYTES,
    RETRY_AFTER_SECS, Refusal, Registration, TOKEN_LEN, TOKEN_PREFIX, is_valid_token,
    is_valid_url_secret, normalize_host,
};

/// What the relay's rooms need to serve the Hubs' requests.
pub(crate) struct WebhookRelay {
    pub(crate) table: RouteTable,
    pub(crate) public_host: String,
}

#[cfg(test)]
mod tests;
