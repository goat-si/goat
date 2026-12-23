//! When the supervisor stops trying a Rust Pen that was selected by default and hands the node to Go (Phase 4b,
//! docs/design/devlog/2026-12-23-rust-pen-default-go-fallback.md). Every bound here is per supervisor, and the move is one
//! way for the process ([crate::pen_node::FallbackPlan]), so Rust and Go never take turns.

use goat2_contracts::PenImplFallbackReason;
use goat2_mesh::pen::ImplFallback;

use super::*;

/// How often in a row goat2-pen-rust may fail to start, exit early or fail its health check as the host's child.
pub const MAX_RUST_START_FAILURES: u32 = 3;
/// How many probe intervals in a row (30 s by default) the host waits for a Rust service or an unusable socket.
pub const MAX_RUST_STANDBY_PROBES: u32 = 6;
/// The most of the child's last stderr line a fallback reason quotes.
const MAX_QUOTED_STDERR_CHARS: usize = 200;

/// Counts what the switch step alone cannot see: a daemon that never answers, or one that answers and goes away again.
#[derive(Debug, Default)]
pub(super) struct RustAttempts {
    standby: u32,
    lost: u32,
}

impl RustAttempts {
    /// One more standby pass. A node the person stopped (a `down` or `left` marker) waits for them and is no failure.
    pub(super) fn standby(&mut self, config: &SupervisorConfig) -> Option<ImplFallback> {
        if stop_marker_present(&config.pen_home) {
            *self = Self::default();
            return None;
        }
        self.standby = self.standby.saturating_add(1);
        (gives_way(config) && self.standby >= MAX_RUST_STANDBY_PROBES).then(|| {
            start_failed(format!(
                "no goat2-pen-rust daemon answered on the control socket in {} checks",
                self.standby
            ))
        })
    }

    /// An attached Rust daemon went away after `ran`. One that worked for the stable-run time starts the count over, and
    /// so does one the person stopped.
    pub(super) fn lost(
        &mut self,
        config: &SupervisorConfig,
        ran: Duration,
    ) -> Option<ImplFallback> {
        self.standby = 0;
        if ran >= config.stable_run_threshold || stop_marker_present(&config.pen_home) {
            self.lost = 0;
            return None;
        }
        self.lost = self.lost.saturating_add(1);
        (gives_way(config) && self.lost >= MAX_RUST_START_FAILURES).then(|| {
            start_failed(format!(
                "goat2-pen-rust stopped answering {} times soon after it started",
                self.lost
            ))
        })
    }
}

fn start_failed(detail: String) -> ImplFallback {
    ImplFallback::new(PenImplFallbackReason::StartFailed, detail)
}

fn gives_way(config: &SupervisorConfig) -> bool {
    config.pen_impl == goat2_mesh::pen::PenImpl::Rust
        && config.fallback.as_ref().is_some_and(|p| p.go_found)
}

/// The fallback once the Rust child failed [MAX_RUST_START_FAILURES] times in a row.
pub(super) fn child_failed(
    config: &SupervisorConfig,
    failures: u32,
    last_exit: Option<&PenExitInfo>,
) -> Option<ImplFallback> {
    if !gives_way(config) || failures < MAX_RUST_START_FAILURES {
        return None;
    }
    let mut detail = format!("goat2-pen-rust failed {failures} times in a row");
    if let Some(exit) = last_exit {
        detail.push_str(&format!(" (last: {}", exit.reason));
        if let Some(line) = exit
            .stderr_tail
            .as_deref()
            .and_then(|tail| tail.lines().rev().find(|l| !l.trim().is_empty()))
        {
            let quoted: String = line.trim().chars().take(MAX_QUOTED_STDERR_CHARS).collect();
            detail.push_str(&format!(": {quoted}"));
        }
        detail.push(')');
    }
    Some(ImplFallback::new(
        PenImplFallbackReason::StartFailed,
        detail,
    ))
}

/// Hands the node to Go. The supervisor ends right after; the host starts one for Go.
pub(super) fn fall_back(config: &SupervisorConfig, fallback: ImplFallback) {
    if let Some(plan) = &config.fallback {
        plan.fall_back(fallback);
    }
}

#[cfg(test)]
#[path = "fallback_tests.rs"]
mod tests;
