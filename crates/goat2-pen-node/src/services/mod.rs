//! Services: the `service.register` holder (queue 16, 4,096-byte op lines) and its ops `service.clients`,
//! `service.clients.vouch`, `service.invite` and `service.invite.cancel`; PENSVC/1 delivery (nonce, HMAC,
//! identity line); `service.dial`, `service.dial.direct` and `service.dial.primary` (a separate pool of 512 slots
//! that releases the control slot, 1 MiB frames). Every reply that marks the implementation carries `"impl":"rust"`
//! (`registered`, `ready`; switch contract), and every op here runs only on a verified connection (P2-A's gate).
//!
//! - [`ServicesLane`] attaches the lane (`daemon.install(&ServicesLane::with_opener(..))`); [`Services`] is its state.
//! - [`SessionOpener`] is the port lane P2-D implements for outgoing sessions; [`Services::serve_stream`] is what
//!   P2-D calls for an accepted service stream.
//! - [`Services::client_registrations`] is lane P2-H's view of the registrations; P2-H's [`ClientEvents`] hook
//!   ([`Services::set_client_events`]) hears every change that ends what its clients rely on, once it is visible.
//!   [`Services::revoke_all_service_clients_with_ids`] and [`Services::clear_service_invites`] are the account
//!   deletion's calls (lane P2-G).
//!
//! Ports: `pen/internal/daemon/services.go`, `servicedial.go`, `holder.go`, `clientops.go` (the registration
//! state; client admission itself is P2-H's `clients.go`), and the texts of `addrs.go` and `push.go` the dial and
//! the CLI verbs share. Design and proofs: `docs/design/devlog/2026-12-18-pen-host-rust-migration-p2-e-services.md`.
//!
//! Owner: lane P2-E (services).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").
//! The lane adds its files in this folder and declares them here; `lib.rs` and `Cargo.toml` belong to the P2-A
//! integrator.

mod book;
mod clients_port;
pub mod deliver;
pub mod dial;
mod gate;
mod holder;
pub mod lane;
pub mod opener;
mod ops;
pub mod register;

pub use book::MAX_SERVICES;
pub use clients_port::ClientEvents;
pub use deliver::{ANSWER_CAP, DeliveryError};
pub use dial::{MAX_DIAL_FRAME, MAX_EARLY, exact_member, same_relay};
pub use holder::{HOLDER_DRAIN_CAP, HOLDER_QUEUE_CAP};
pub use lane::{
    DirectCandidates, MAX_DELIVERIES, MAX_DELIVERIES_CAP, RelayPlanFn, SERVICE_DIAL_DIRECT_FEATURE,
    SERVICE_DIAL_FEATURE, SERVICE_DIAL_PRIMARY_FEATURE, ServiceLimits, Services, ServicesConfig,
    ServicesLane, clamp_max_deliveries,
};
pub use opener::{OpenFailure, OpenFuture, OpenRequest, Opened, SessionOpener, Target, path_line};
pub use register::SERVICE_NAME_RULE;
