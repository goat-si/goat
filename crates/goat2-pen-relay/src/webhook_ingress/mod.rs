//! Public webhook ingress at the relay edge (Backlog B-02, Stage 1; devlog
//! `docs/design/devlog/2026-12-18-bot-sprint-w2-b02-public-webhook-ingress.md`).
//!
//! A self-contained, isolated HTTP edge: [`WebhookIngress::handle`] serves `POST /v1/hooks/{opaque_token}`
//! (optionally `/{url_secret}`) and `GET /healthz`, and nothing else: no relay socket, admin, share or gateway
//! route. Each token resolves through the [`RegistrationTable`] (fenced by a monotonic `hub_epoch`, the account's
//! entitlement and the request `Host` of its custom domain) to the Hub node that serves it. The edge checks the
//! request like the host's own ingress (internal headers, non-ASCII values and repeated names are a `400`; the body
//! cap is enforced on `Content-Length` and while streaming, a `413`), frames it with the verified TCP peer address
//! (never a caller's `X-Forwarded-For`) and waits only for the Hub's durable SQLite commit:
//!
//! | outcome | answer |
//! |---|---|
//! | committed | `200` |
//! | already committed (replay window, incl. 72h) | `409` |
//! | Hub offline, pinned webhook | `503 hub_webhook_pinned_offline`, `Retry-After: 5` |
//! | Hub offline / moving (`Migrating`) / outbox full | `503`, `Retry-After: 5` |
//! | uplink live, no commit within `store_deadline` (default 5 s, 2-10 s) | `504 {"error":"hub_store_timeout","retryable":true}` |
//!
//! TLS boundary: HMAC secrets never leave the Hub (the edge forwards the raw request and gets an acknowledgement
//! back). Bearer `Authorization` headers are dropped unless the registration opts in with
//! `hosted_relay_bearer_opt_in`; bearer routes default to host-terminated TLS on the host's isolated listener.
//!
//! Stage 1 is self-contained: the relay core attaches [`HubUplink`] (the Pen framing to the Hub node) and serves
//! this router on its listener in Stage 2, after lane P3-D lands `serve` and `extensions`.

mod edge;
mod registry;
mod wire;

pub use edge::{
    DEFAULT_BODY_READ_TIMEOUT, DEFAULT_STORE_DEADLINE, HEALTHZ_BODY, HubUplink, IngressSettings,
    MAX_STORE_DEADLINE, MIN_STORE_DEADLINE, UplinkClosed, UplinkState, WebhookIngress,
    ack_response,
};
pub use registry::{
    BindingState, BindingView, NodeKeys, RegisterError, RegistrationTable, WebhookEntitlements,
};
pub use wire::{
    BindUpdate, DEFAULT_MAX_BODY_BYTES, Delivery, EdgeAck, LeaseRevoked, MAX_BODY_BYTES,
    RETRY_AFTER_SECS, Registration, TOKEN_LEN, TOKEN_PREFIX, is_valid_token, is_valid_url_secret,
    normalize_host,
};

#[cfg(test)]
mod tests;
