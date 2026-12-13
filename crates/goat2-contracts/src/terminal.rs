//! Terminals in the drawer and panel tabs (lane P3-T, Part 3).
//!
//! The host keeps terminals in herdr-core and streams their output; the UI draws it with libghostty.
//! Shapes follow GOAT v1 `packages/contracts/src/terminal.ts` where they still fit (thread-scoped
//! open, write, resize, close and an output stream with a cursor); positions count bytes of one attach's
//! buffer, so they travel with that attach's `epoch`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::ThreadId;

/// A terminal the host owns for a thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSummary {
    /// The terminal core's address (`t7`), never reused by that core.
    pub terminal_id: String,
    pub thread_id: ThreadId,
    pub cwd: String,
    /// Program and arguments; the machine's shell when the person did not pick one.
    pub argv: Vec<String>,
    pub title: String,
    pub cols: u16,
    pub rows: u16,
    /// False once the program ended (its last output stays readable).
    pub live: bool,
}

/// Where a reader is in a terminal's output. `position` counts bytes of the attach named by `epoch`;
/// a cursor from another attach makes the host replay from the start with `reset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalCursor {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub epoch: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub position: u64,
}

crate::open_enum! {
    /// Why a terminal's stream ended (herdr-core terminal `reason`, plus GOAT's own).
    pub enum TerminalExitReason => TerminalExitReasonKnown {
    Exited => "exited",
    Killed => "killed",
    /// A kept terminal lost its program; the core starts a new shell and the same subscription
    /// continues with it (`terminal_output` with `reset`).
    Signaled => "signaled",
    ServerStop => "server_stop",
    HostShutdown => "host_shutdown",
    HolderLost => "holder_lost",
    StoppedByRestart => "stopped_by_restart",
    /// The host lost its connection to the terminal core; the subscription reattaches when it can
    /// (`terminal_output` with `reset`) and ends with an `error` frame when it cannot.
    CoreDisconnected => "core_disconnected",
    /// The terminal no longer carries this GOAT's labels (a person took it over).
    NotOwned => "not_owned",
    }
}

/// Lifecycle of one terminal, as the host tells a subscriber. Distinct from the output stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerminalWireStatus {
    Starting,
    Running,
    Exited,
    Error,
}

/// `terminal_status`: the terminal's lifecycle, including while its output is still readable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalStatusEvent {
    pub terminal_id: String,
    pub status: TerminalWireStatus,
    pub live: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub signal: Option<i32>,
}

/// `terminal_resume`: this subscription continued an attach (`resumed`) or started one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalResumeEvent {
    pub terminal_id: String,
    pub cursor: TerminalCursor,
    pub resumed: bool,
}
