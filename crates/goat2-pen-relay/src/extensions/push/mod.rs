//! Push (`/v1/push/*`): the doorbell service (device registry, ownership and replay state on disk, notify with
//! dedupe, coalescing and rate limits, delivery workers), its HTTP handlers, and the APNs and FCM providers.
//!
//! Ports: `pen/internal/relayserver/push_provider.go` ([`provider`]), `push_jwt.go` ([`jwt`]),
//! `push_apns.go` ([`apns`]), `push_fcm.go` ([`fcm`]), `push.go` ([`service`]) and `push_http.go`
//! ([`http`]).
//!
//! Owner: lane P3-D.

pub mod apns;
pub mod fcm;
pub mod http;
pub mod jwt;
pub mod provider;
pub mod sealed;
pub mod service;

pub use provider::{
    PushMessage, PushOutcome, PushProvider, PushProviderError, PushTarget, valid_push_kind,
};
