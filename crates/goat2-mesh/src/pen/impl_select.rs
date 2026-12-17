//! Which Pen 2 implementation this host process drives: Go `goat2-pen` (the default) or the opt-in Rust
//! `goat2-pen-rust` (Phase 0 blueprint `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`, "Host opt-in
//! switch contract", D1 and D5).
//!
//! `GOAT_PEN_IMPL` is read once per process. Unset, empty and `go` keep today's executables and today's control
//! traffic byte for byte; `rust` (exact, lowercase) selects `goat2-pen-rust` / `goat2-dev-pen-rust` and makes every
//! control connection prove, on that same connection, that a Rust daemon accepted it ([super::connect]); any other
//! value is Go plus one warning that names it.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use super::home::PenChannel;

/// The variable that selects the implementation (D1). It cannot collide with Go's own `GOAT2_PEN_*` /
/// `GOAT2_DEV_PEN_*`, and agent-spawned processes already drop every `GOAT_PEN_*` variable.
pub const PEN_IMPL_ENV: &str = "GOAT_PEN_IMPL";

/// The request that proves the implementation on the connection that then carries the real request. A Rust daemon
/// answers a compact status that starts with `"impl":"rust"` and reads one more request line; Go ignores `continue`,
/// answers `status` without `impl` and closes.
pub const IMPL_CHECK_LINE: &[u8] = b"{\"op\":\"status\",\"continue\":true}\n";

/// The code a Rust daemon puts on its refusal of a side effect asked for on a connection that did not pass the check
/// (`{"error":"pen impl: unverified client","code":"impl_unverified"}`). Go never sends it.
pub const IMPL_UNVERIFIED_CODE: &str = "impl_unverified";

/// The Rust-only op that stops a Rust daemon without writing the `down` marker (the default host's rollback branch).
pub const IMPL_YIELD_LINE: &[u8] = b"{\"op\":\"impl.yield\"}\n";

/// A Pen implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PenImpl {
    Go,
    Rust,
}

impl PenImpl {
    pub fn as_str(self) -> &'static str {
        match self {
            PenImpl::Go => "go",
            PenImpl::Rust => "rust",
        }
    }
}

/// What `GOAT_PEN_IMPL` selected for this process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplSelection {
    pub requested: PenImpl,
    /// A value that was neither empty, `go` nor `rust` (lossy UTF-8): ignored, Go runs, and the host says so once.
    pub ignored: Option<String>,
}

impl ImplSelection {
    /// The default: Go, nothing ignored.
    pub const GO: ImplSelection = ImplSelection {
        requested: PenImpl::Go,
        ignored: None,
    };

    /// The opt-in: Rust.
    pub const RUST: ImplSelection = ImplSelection {
        requested: PenImpl::Rust,
        ignored: None,
    };

    /// Reads one `GOAT_PEN_IMPL` value (None: unset).
    pub fn from_value(value: Option<&OsStr>) -> Self {
        let Some(value) = value else {
            return Self::GO;
        };
        match value.to_str() {
            Some("") | Some("go") => Self::GO,
            Some("rust") => Self::RUST,
            _ => ImplSelection {
                requested: PenImpl::Go,
                ignored: Some(value.to_string_lossy().into_owned()),
            },
        }
    }

    pub fn is_rust(&self) -> bool {
        self.requested == PenImpl::Rust
    }

    /// The executable's file name for a channel: today's `goat2-pen` / `goat2-dev-pen` for Go, `goat2-pen-rust` /
    /// `goat2-dev-pen-rust` for Rust (never `goat2-pen-rs`, the phone library), plus `.exe` on Windows.
    pub fn binary_name(&self, channel: PenChannel) -> String {
        let base = match (channel, self.requested) {
            (PenChannel::Release, PenImpl::Go) => "goat2-pen",
            (PenChannel::Dev, PenImpl::Go) => "goat2-dev-pen",
            (PenChannel::Release, PenImpl::Rust) => "goat2-pen-rust",
            (PenChannel::Dev, PenImpl::Rust) => "goat2-dev-pen-rust",
        };
        format!("{base}{}", std::env::consts::EXE_SUFFIX)
    }

    /// The warning for an ignored value, once per process in the host log and in diagnostics.
    pub fn warning(&self) -> Option<String> {
        self.ignored.as_ref().map(|v| {
            format!("{PEN_IMPL_ENV}={v:?} is neither go nor rust; the host runs Go goat2-pen")
        })
    }
}

/// The diagnostic when `rust` is selected and its executable is not on this machine: Pen stays off (D5).
pub fn rust_binary_missing(channel: PenChannel) -> String {
    let name = ImplSelection::RUST.binary_name(channel);
    format!("pen impl rust requested, {name} not found")
}

/// The diagnostic when `rust` is selected and the daemon that answers is Go.
pub const IMPL_MISMATCH_GO: &str = "pen impl mismatch: rust requested, running daemon is go";

/// This process's selection, read from `GOAT_PEN_IMPL` the first time it is asked for.
pub fn impl_selection() -> &'static ImplSelection {
    static SELECTION: OnceLock<ImplSelection> = OnceLock::new();
    SELECTION.get_or_init(|| ImplSelection::from_value(std::env::var_os(PEN_IMPL_ENV).as_deref()))
}

/// Node folders whose daemon the default host's supervisor found to be a Rust one (it answered `status` with an
/// `impl` other than go). While a folder is listed, the default path opens no `pipe` process for it: nothing is
/// dialed through a Rust leftover, whether its yield is still running or failed. Keyed by folder, so one process that
/// watches several scratch nodes (tests) keeps them apart.
fn rust_daemons() -> &'static Mutex<BTreeSet<PathBuf>> {
    static SEEN: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();
    SEEN.get_or_init(|| Mutex::new(BTreeSet::new()))
}

/// Records whether the daemon of the node in `dir` is a Rust one (the supervisor's probe on the default path).
pub fn report_rust_daemon(dir: &Path, present: bool) {
    let mut seen = rust_daemons().lock().unwrap_or_else(|p| p.into_inner());
    if present {
        seen.insert(dir.to_path_buf());
    } else {
        seen.remove(dir);
    }
}

/// True while the supervisor reports a Rust daemon for the node in `dir`.
pub fn rust_daemon_reported(dir: &Path) -> bool {
    rust_daemons()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(dir)
}

/// True when a reply carries the Rust implementation marker: an `impl` member with any value but `go` (the
/// default path's rule for `status`, `watch.snapshot`, `t=registered` and `t=ready`; Go sends `impl` nowhere).
pub fn marked_rust(reply: &serde_json::Value) -> bool {
    reply
        .get("impl")
        .is_some_and(|v| v.as_str() != Some(PenImpl::Go.as_str()))
}

/// True when a refusal line carries [IMPL_UNVERIFIED_CODE].
pub fn refused_unverified(reply: &serde_json::Value) -> bool {
    reply.get("code").and_then(|c| c.as_str()) == Some(IMPL_UNVERIFIED_CODE)
}

#[cfg(test)]
#[path = "impl_select_tests.rs"]
mod tests;
