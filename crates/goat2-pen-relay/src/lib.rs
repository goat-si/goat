//! Pen relay served by `goat2-pen-rust relay serve`, ported from `pen/internal/relayserver`. [`RelayService`]
//! connects the listeners to the relay core. [`contract`] defines limits and close codes, [`route`] separates
//! public and admin handlers, and [`config::Config`] holds settings. Layer 3 excludes `goat2-host*` (D10) and
//! `quinn`.

pub mod accounting;
pub mod budget;
pub mod clock;
pub mod config;
pub mod contract;
pub mod error;
pub mod extensions;
pub mod hooks;
pub mod policy;
pub mod readiness;
pub mod room;
pub mod route;
pub mod serve;
pub mod service;
pub mod transport;
pub mod tunnel;
pub mod webhook_ingress;

pub use clock::{Clock, SystemClock};
pub use config::Config;
pub use contract::Limits;
pub use error::Error;
pub use hooks::{Hooks, NoHooks, ReadKind, Role};
pub use readiness::{RelayReadiness, RelayReadinessInput, RelayReadinessState};
pub use route::Route;
pub use service::{Body, MemoryPressure, Peer, RelayService};
pub use transport::{CapAdmission, CapListener, CoreMeterState, CoreRelayFactory, Relay, Wiring};
