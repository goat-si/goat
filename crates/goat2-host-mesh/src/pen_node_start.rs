//! What this host's Pen does at start for its implementation (`GOAT_PEN_IMPL`, the Labs setting, or Rust by default), and
//! how it moves to Go when the default Rust cannot run (Phase 4b, docs/design/devlog/2026-12-23-rust-pen-default-go-fallback.md).
//!
//! The move happens once per host process and is never silent: diagnostics keep the reason as the Pen implementation's
//! problem, the host log says it, and `host_status.penImpl.fallbackReason` carries it to Settings. The next start tries
//! Rust again. With `GOAT_PEN_IMPL=rust` there is no plan and nothing moves: Pen stays off or in standby (D5).

use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::PenImplFallbackReason;
use goat2_host_diagnostics::HostDiagnostics;
use goat2_mesh::pen::{ImplFallback, ImplSelection, PenImpl, PenNode};
use tokio::sync::Notify;

use super::*;

/// What the selected implementation means for this host's Pen at start, with its diagnostics reporter.
pub struct ImplStart {
    /// Row 1: `GOAT_PEN_IMPL=rust` and its executable is not on this machine. Pen stays off for this host: no service
    /// loop, no supervisor, no adoption, no Go instead (D5).
    pub pen_off: bool,
    /// Reports implementation problems into diagnostics with the selection and the resolved executable (D10). After a
    /// fallback every report starts with why Go runs.
    pub report: Option<Report<Option<String>>>,
    /// How Rust gives way to Go; None when Go runs already or `GOAT_PEN_IMPL` decided.
    pub fallback: Option<FallbackPlan>,
}

/// How a host whose Rust was selected by default moves to Go.
#[derive(Clone)]
pub struct FallbackPlan {
    /// Whether this machine has a Go executable to start. Without one a Rust that does not start is tried again
    /// instead; a Go daemon that already runs is still followed.
    pub go_found: bool,
    move_to_go: Report<ImplFallback>,
    moved: Arc<Notify>,
}

impl std::fmt::Debug for FallbackPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FallbackPlan")
            .field("go_found", &self.go_found)
            .finish_non_exhaustive()
    }
}

impl FallbackPlan {
    /// A plan that hands each fallback to `move_to_go` (tests; [impl_start] makes the host's).
    pub fn new(go_found: bool, move_to_go: impl Fn(ImplFallback) + Send + Sync + 'static) -> Self {
        Self {
            go_found,
            move_to_go: Report(Arc::new(move_to_go)),
            moved: Arc::new(Notify::new()),
        }
    }

    /// Moves this host to Go. The caller stops driving Rust; whoever waits in [Self::moved] starts Go.
    pub fn fall_back(&self, fallback: ImplFallback) {
        (self.move_to_go.0)(fallback);
        self.moved.notify_one();
    }

    /// Resolves once [Self::fall_back] ran.
    pub async fn moved(&self) {
        self.moved.notified().await;
    }

    /// For a host that starts no Pen itself (`GOAT2_MANAGED_PEN=off`): moves to Go when the daemon the person runs is a
    /// Go one, which nothing here would ever swap.
    pub async fn follow_unmanaged(&self, node: &PenNode) {
        if let NodeAnswer::Go(_) = probe_node(node, PenImpl::Rust, Duration::from_secs(2)).await {
            self.fall_back(ImplFallback::new(
                PenImplFallbackReason::SwapFailed,
                format!(
                    "{} and {}=off keeps this host from replacing it",
                    goat2_mesh::pen::IMPL_MISMATCH_GO,
                    goat2_mesh::pen::MANAGED_PEN_ENV
                ),
            ));
        }
    }
}

/// Resolves once `plan` moved the host to Go; never without a plan.
pub async fn moved_to_go(plan: Option<&FallbackPlan>) {
    match plan {
        Some(plan) => plan.moved().await,
        None => std::future::pending().await,
    }
}

/// Reads this process's selection, resolves its executable, says an ignored value or a missing Rust executable once
/// in diagnostics (and the log), and answers whether Pen stays off. A default Rust whose executable is missing falls
/// back to Go here. Called again after a fallback, for Go.
pub fn impl_start(channel: PenChannel, diagnostics: Option<&HostDiagnostics>) -> ImplStart {
    let find = |s: &ImplSelection| crate::pen_links::pen_binary_for(channel, s);
    let may_fall_back = || {
        goat2_mesh::pen::impl_fallback().is_none()
            && goat2_mesh::pen::impl_resolution().may_fall_back()
    };
    if may_fall_back() && find(goat2_mesh::pen::impl_selection()).is_none() {
        fall_back_here(ImplFallback::new(
            PenImplFallbackReason::BinaryMissing,
            goat2_mesh::pen::rust_binary_missing(channel),
        ));
    }
    let mut start = start_with(
        goat2_mesh::pen::impl_selection(),
        goat2_mesh::pen::impl_fallback(),
        channel,
        diagnostics,
        find,
    );
    goat2_mesh::pen::report_rust_binary_missing(start.pen_off); // host_status.penImpl.blocked (Phase 4a-2)
    start.fallback = may_fall_back()
        .then(|| FallbackPlan::new(find(&ImplSelection::GO).is_some(), fall_back_here));
    start
}

/// Moves this process to Go and says so in the log (diagnostics hear it from the next [impl_start]).
fn fall_back_here(fallback: ImplFallback) {
    let reason = fallback.reason;
    let problem = fallback.problem();
    if goat2_mesh::pen::fall_back_to_go(fallback) {
        tracing::warn!(target: "goat2_host::pen_impl", ?reason, %problem, "fell back to Go goat2-pen");
    }
}

/// [impl_start] for an explicit selection and executable lookup (tests answer for them), with no fallback.
pub fn impl_start_with(
    selection: &ImplSelection,
    channel: PenChannel,
    diagnostics: Option<&HostDiagnostics>,
    find: impl FnOnce(&ImplSelection) -> Option<PathBuf>,
) -> ImplStart {
    start_with(selection, None, channel, diagnostics, find)
}

pub(super) fn start_with(
    selection: &ImplSelection,
    fallback: Option<&ImplFallback>,
    channel: PenChannel,
    diagnostics: Option<&HostDiagnostics>,
    find: impl FnOnce(&ImplSelection) -> Option<PathBuf>,
) -> ImplStart {
    use goat2_host_diagnostics::host_diagnostics::PenImplReport;
    let binary = find(selection);
    let pen_off = selection.is_rust() && binary.is_none();
    let missing = pen_off.then(|| goat2_mesh::pen::rust_binary_missing(channel));
    if let Some(warning) = selection.warning() {
        tracing::warn!(%warning, "GOAT_PEN_IMPL ignored");
    }
    if let Some(missing) = &missing {
        tracing::warn!(%missing, "Pen stays off for this host");
    }
    let fell_back = fallback.map(ImplFallback::problem);
    let report = diagnostics.cloned().map(|d| {
        let (selected, ignored) = (selection.requested.as_str(), selection.ignored.clone());
        Report(Arc::new(move |problem: Option<String>| {
            // the fallback stays the standing problem while Go runs in Rust's place, whatever Go reports later
            let problem = match (&fell_back, problem) {
                (Some(why), Some(p)) => Some(format!("{why}; {p}")),
                (why, p) => p.or_else(|| why.clone()),
            };
            d.report_pen_impl(PenImplReport::of(
                selected,
                ignored.as_deref(),
                binary.as_deref(),
                problem,
            ))
        }) as Arc<dyn Fn(Option<String>) + Send + Sync>)
    });
    if let Some(r) = &report {
        (r.0)(missing);
    }
    ImplStart {
        pen_off,
        report,
        fallback: None,
    }
}

#[cfg(all(test, unix))]
#[path = "pen_node_start_tests.rs"]
mod tests;
