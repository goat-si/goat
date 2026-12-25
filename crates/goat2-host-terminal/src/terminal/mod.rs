//! Terminals for the drawer and panel tabs (lane P3-T).
//!
//! GOAT 2 runs no PTY itself: terminals live in herdr-core (`hc`, Apache-2.0), which keeps them alive
//! across host and app restarts (decision "CLI runner", PRD part3/stack.md #4). The host talks to the
//! machine's core over its local socket ([`client`]), lists, attaches and closes only terminals that carry
//! its own labels ([`service`]), and keeps one bounded replay buffer per attached terminal
//! ([`history`], port of GOAT v1 `BoundedTerminalHistory.ts`) to fan output out to UI subscribers.

pub mod client;
pub mod conpty_dec9001;
pub mod frame;
pub mod history;
pub mod lease;
pub mod osc7501;
pub mod paths;
mod ports;
pub mod pty_handoff;
pub mod service;
pub mod ssh_master;
pub mod tui;

#[cfg(all(any(test, feature = "test-support"), unix))]
pub mod fake_core;
#[cfg(test)]
mod lease_tests;
#[cfg(test)]
mod osc7501_parity_tests;
#[cfg(test)]
mod osc7501_tests;
#[cfg(all(test, unix))]
mod tests;

pub use client::{HcClient, HcError, HcVersionStatus, StreamEvent};
pub use conpty_dec9001::{
    Dec9001Event, Dec9001InputSegment, Dec9001Snapshot, Dec9001Tracker,
    partition_dec9001_input_segments, split_input_preserving_sequences,
};
pub use frame::FrameWriteFate;
pub use history::{BoundedHistory, HistoryRead};
pub use lease::{
    AcquireTypingLease, InputAck, InputRejected, LeaseAcquireResult, LeaseChangeReason, LeaseClock,
    LeaseHolderChanged, LeaseReleaseResult, LeaseTakeoverAudit, LeaseTakeoverResult,
    ManualLeaseClock, MonotonicLeaseClock, PaneInput, PaneInputTransportClient, ReleaseLease,
    TakeoverLease, TypingLeaseGrant, TypingLeaseSnapshot, WriteOutcome,
};
pub use osc7501::{
    BlockedKind, EffectiveProgramState, NativeAgentStatus, Osc7501Event, Osc7501Parser,
    OscParseRejectReason, ProgramStateKind, ProgramStateRecord, ProgramStateSource,
    ProgramStateStore, ResumeReport,
};
pub use service::{
    CheckedPaste, CheckedWrite, GridChange, HcDaemonDiagnostics, LABEL_AGENT_OWNER, LABEL_DATA,
    LABEL_THREAD, OpenTerminals, PendingEnter, ScreenRead, ScreenRevision, StableScreen,
    StaleInput, TerminalActivity, TerminalConfig, TerminalError, TerminalEvent, TerminalForeground,
    TerminalInfo, TerminalService,
};

/// The herdr-core release GOAT 2 is built and tested against (lane G bundles this version).
pub const HC_PINNED_VERSION: &str = "0.1.23";
