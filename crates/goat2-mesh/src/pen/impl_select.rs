//! Which Pen 2 implementation this host process drives: Go `goat2-pen` (the default) or the opt-in Rust
//! `goat2-pen-rust` (Phase 0 blueprint `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`, "Host opt-in
//! switch contract", D1 and D5).
//!
//! `GOAT_PEN_IMPL` is read once per process. Unset, empty and `go` keep today's executables and today's control
//! traffic byte for byte; `rust` (exact, lowercase) selects `goat2-pen-rust` / `goat2-dev-pen-rust` and makes every
//! control connection prove, on that same connection, that a Rust daemon accepted it ([super::connect]); any other
//! value is Go plus one warning that names it.
//!
//! Phase 4a-1 (docs/design/devlog/2026-12-19-pen-host-rust-phase4a-1-service-and-labs.md) adds the host's Labs
//! setting (`HostSettings.penImpl`) below the variable: a host passes it once at start ([init_impl_selection]),
//! before anything reads the selection. A set, non-empty `GOAT_PEN_IMPL` always wins (an unknown value too: Go with
//! its warning); unset or empty, the setting decides; without either, Go. Processes that never pass a setting (the
//! host CLI, tools) keep the variable-only rule.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use goat2_contracts::{PenImplBlocked, PenImplChoice, PenImplSource, PenImplStatus};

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
    &impl_resolution().selection
}

/// A selection with what decided it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedImpl {
    pub selection: ImplSelection,
    pub source: PenImplSource,
}

impl ResolvedImpl {
    /// The precedence: a set, non-empty `GOAT_PEN_IMPL` (`env`), then the Labs `setting`, then Go.
    pub fn resolve(env: Option<&OsStr>, setting: Option<PenImplChoice>) -> ResolvedImpl {
        if let Some(value) = env.filter(|v| !v.is_empty()) {
            return ResolvedImpl {
                selection: ImplSelection::from_value(Some(value)),
                source: PenImplSource::Env,
            };
        }
        match setting {
            Some(PenImplChoice::Rust) => ResolvedImpl {
                selection: ImplSelection::RUST,
                source: PenImplSource::Setting,
            },
            Some(PenImplChoice::Go) | None => ResolvedImpl {
                selection: ImplSelection::GO,
                source: PenImplSource::Default,
            },
        }
    }

    /// What `host_status.penImpl` reports, without the run state (`blocked` is None; see [impl_status]).
    pub fn status(&self) -> PenImplStatus {
        PenImplStatus {
            active: match self.selection.requested {
                PenImpl::Go => PenImplChoice::Go,
                PenImpl::Rust => PenImplChoice::Rust,
            },
            source: self.source,
            blocked: None,
        }
    }

    /// [ResolvedImpl::status] with `blocked` for a Rust selection that is not running (Phase 4a-2): its executable is
    /// missing (`binary_missing`), or the Pen supervisor has no healthy Rust daemon (`running` false). Go has none.
    pub fn status_with(&self, binary_missing: bool, running: bool) -> PenImplStatus {
        let mut status = self.status();
        if self.selection.is_rust() {
            status.blocked = if binary_missing {
                Some(PenImplBlocked::BinaryMissing)
            } else if !running {
                Some(PenImplBlocked::NotRunning)
            } else {
                None
            };
        }
        status
    }
}

fn resolution_cell() -> &'static OnceLock<ResolvedImpl> {
    static RESOLVED: OnceLock<ResolvedImpl> = OnceLock::new();
    &RESOLVED
}

/// This process's selection and its source: as [init_impl_selection] fixed it, or from `GOAT_PEN_IMPL` alone the first
/// time it is asked for in a process that passes no setting.
pub fn impl_resolution() -> &'static ResolvedImpl {
    resolution_cell()
        .get_or_init(|| ResolvedImpl::resolve(std::env::var_os(PEN_IMPL_ENV).as_deref(), None))
}

static RUST_BINARY_MISSING: AtomicBool = AtomicBool::new(false);
static PEN_RUNNING: AtomicBool = AtomicBool::new(false);

/// Ticks when [impl_status] changes, so the host_status feed sends it again (the supervisor reports health on every
/// probe; only a change ticks).
fn impl_changes() -> &'static tokio::sync::watch::Sender<u64> {
    static CHANGES: OnceLock<tokio::sync::watch::Sender<u64>> = OnceLock::new();
    CHANGES.get_or_init(|| tokio::sync::watch::channel(0).0)
}

fn record(flag: &AtomicBool, value: bool) {
    if flag.swap(value, Ordering::Relaxed) != value {
        impl_changes().send_modify(|n| *n = n.wrapping_add(1));
    }
}

/// Changes whenever [impl_status] may report something new.
pub fn watch_impl_status() -> tokio::sync::watch::Receiver<u64> {
    impl_changes().subscribe()
}

/// Records whether the host's Pen start found no executable for a Rust selection (Pen then stays off for the life of
/// the process). Called once by the host's Pen start.
pub fn report_rust_binary_missing(missing: bool) {
    record(&RUST_BINARY_MISSING, missing);
}

/// Records whether the host's Pen supervisor has a healthy daemon now. With `rust` selected its health probe passes
/// only for a daemon that proved it is Rust on the connection ([IMPL_CHECK_LINE]), so healthy means a Rust daemon runs.
pub fn report_pen_running(running: bool) {
    record(&PEN_RUNNING, running);
}

/// `host_status.penImpl`: this process's selection, its source and, for Rust, why it is not running
/// ([ResolvedImpl::status_with] over what [report_rust_binary_missing] and [report_pen_running] recorded).
pub fn impl_status() -> PenImplStatus {
    impl_resolution().status_with(
        RUST_BINARY_MISSING.load(Ordering::Relaxed),
        PEN_RUNNING.load(Ordering::Relaxed),
    )
}

/// Fixes this process's selection from `GOAT_PEN_IMPL` and the host's Labs `setting`, once, before anything reads it.
/// Err carries the selection already in force when something read it first (the setting then applies at the next
/// start).
pub fn init_impl_selection(
    setting: Option<PenImplChoice>,
) -> Result<&'static ResolvedImpl, &'static ResolvedImpl> {
    let resolved = ResolvedImpl::resolve(std::env::var_os(PEN_IMPL_ENV).as_deref(), setting);
    let cell = resolution_cell();
    match cell.set(resolved) {
        Ok(()) => Ok(impl_resolution()),
        Err(_) => Err(impl_resolution()),
    }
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
