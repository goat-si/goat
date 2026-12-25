//! Phones and browsers (Phase 2b): client admission, phone slots, account phone admission, account room keys,
//! owner lineage, the revocation cache and stream, and temporary web clients.
//!
//! - [`ClientsLane`] attaches the lane (`daemon.install(&ClientsLane::new(cfg))`); [`Clients`] is its state.
//! - Built with P2-D's [`crate::sessions::Sessions`], the lane serves the `Client`, `ServicePair`, `AccountPhone` and
//!   `AccountRoomKey` desks there and adds the revocation cache to admission's signals.
//! - The state of other lanes comes through [`ports`]: P2-E's registrations ([`Registrations`]), P2-G's account
//!   ([`AccountPort`]), the paths to a member ([`PeerPaths`]), P2-D's member sessions ([`MemberSessions`]) and P2-F's
//!   answer to a phone's direct-address ask ([`DirectAddrs`], served as the `addrs` desk when set). Lane P2-E reaches
//!   this lane through `services::ClientEvents` (a list change, a registration's end, the account deletion's revocation)
//!   and lane P2-G through [`AccountHooks`] (`account::ports::ClientHooks`); [`Clients::account_reset`] is the same
//!   reset as one call.
//!
//! Every client session is cut synchronously at the admission gate when the view makes its key a member or a revoked
//! member (4401), when the node fails closed or stops (4404), and before the answer of a list drop, a registration's end,
//! a temporary web revocation or an account reset.
//!
//! Ports: `pen/internal/daemon/clients.go`, `phoneslots.go`, `phone_account_admit.go`, `account_room_key.go`,
//! `owner_lineage.go`, `revocation.go`, `temp_web.go`, `directaddrs.go` (`admitAddrs`, `serveAddrs`), and the client
//! branches of `accept.go`. Design and proofs: `docs/design/devlog/2026-12-18-pen-host-rust-migration-p2-h-clients.md`.
//!
//! Owner: lane P2-H (phone and browser, Phase 2b).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").
//! The lane adds its files in this folder and declares them here; `lib.rs` and `Cargo.toml` belong to the P2-A
//! integrator.

mod account_hooks;
pub mod activity;
mod addrs;
mod admission;
pub mod desk;
pub mod grant;
mod lane;
pub mod lineage;
pub mod live;
mod ops;
pub mod phoneadmit;
pub mod ports;
pub mod revocation;
pub mod revstream;
pub mod roomkey;
mod roomkey_sync;
mod serve;
pub mod slots;
pub mod tempweb;

pub use account_hooks::AccountHooks;
pub use addrs::{AddrsTicket, DirectAnswer, MeshRelays};
pub use admission::{ClientTicket, Refusal, member_or_revoked, web_account_client_id};
pub use lane::{Clients, ClientsConfig, ClientsLane};
pub use ops::OPS;
pub use ports::{
    AccountLock, AccountPort, Bound, CommitFn, ConfiguredPaths, Delivered, DeniedPhone,
    DirectAddrs, Goat2Reg, Holder, MemberSessions, NoAccount, NoMemberSessions, NoRegistrations,
    PeerPaths, Registrations, SignIn, bound_of,
};
pub use roomkey_sync::{
    ERR_PHONE_REVOKED, ERR_SCOPE_CHANGED, ERR_SYNC_REQUIRED, ERR_UNREADABLE, PEER_SYNC_TIMEOUT,
    Scope, paired_at_ms,
};
