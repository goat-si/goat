//! Terminals for the drawer and panel tabs (lane P3-T).
//!
//! GOAT 2 runs no PTY itself: terminals live in herdr-core (`hc`, Apache-2.0), which keeps them alive
//! across host and app restarts (decision "CLI runner", PRD part3/stack.md #4). The host talks to the
//! machine's core over its local socket ([`client`]), lists, attaches and closes only terminals that carry
//! its own labels ([`service`]), and keeps one bounded replay buffer per attached terminal
//! ([`history`], port of GOAT v1 `BoundedTerminalHistory.ts`) to fan output out to UI subscribers.

pub mod client;
pub mod frame;
pub mod history;
pub mod paths;
pub mod service;
pub mod tui;

#[cfg(all(any(test, feature = "test-support"), unix))]
pub mod fake_core;
#[cfg(all(test, unix))]
mod tests;

pub use client::{HcClient, HcError, HcVersionStatus, StreamEvent};
pub use history::{BoundedHistory, HistoryRead};
pub use service::{
    GridChange, HcDaemonDiagnostics, LABEL_AGENT_OWNER, LABEL_DATA, LABEL_THREAD, OpenTerminals,
    TerminalConfig, TerminalError, TerminalEvent, TerminalInfo, TerminalService,
};

/// The herdr-core release GOAT 2 is built and tested against (lane G bundles this version).
pub const HC_PINNED_VERSION: &str = "0.1.22";
