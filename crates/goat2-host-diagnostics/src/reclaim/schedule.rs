//! The background loop of the storage cleanup.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use goat2_host_kit::pressure::{Level, Reason, Signal};

use super::{Area, AreaReport, Context, MAX_HELD, Pass, Reclaimer, StopOnDrop, lock, unix};

/// The first look after a start and every look after it: a cheap check of which area is due.
const LOOK_EVERY: Duration = Duration::from_secs(10 * 60);
/// An area whose last pass finished its work is due again after this.
const DUE_AFTER: Duration = Duration::from_secs(6 * 60 * 60);
/// Also for an area above its high mark whose entries are all too new or in use.
const LOW_DISK_DUE_AFTER: Duration = Duration::from_secs(60 * 60);
const BUDGET: Duration = Duration::from_secs(120);
/// Looks in a row that memory, heat or a stalling host may put off: four hours of them, and on a low disk
/// only [MAX_HELD]. Without an end a machine that is always short of memory would fill its disk.
const MAX_BLOCKED: u32 = 24;

/// What the host says before a pass.
#[derive(Debug, Clone, Default)]
pub struct Gate {
    pub context: Context,
    /// Load or CPU pressure: waits a bounded number of times.
    pub busy: bool,
    /// Memory, thermal or event loop pressure: waits longer, but not for ever ([MAX_BLOCKED]).
    pub blocked: bool,
    pub disk_low: bool,
}

impl Gate {
    /// What the host's pressure means here. A low disk counts beside any other reason: it is when a
    /// pass is needed most.
    pub fn of(context: Context, reasons: &[Reason]) -> Self {
        let any = |signals: &[Signal]| {
            reasons
                .iter()
                .any(|reason| reason.level != Level::Ok && signals.contains(&reason.signal))
        };
        Self {
            context,
            busy: any(&[Signal::Load, Signal::Cpu]),
            blocked: any(&[Signal::Memory, Signal::Thermal, Signal::EventLoop]),
            disk_low: any(&[Signal::Disk]),
        }
    }
}

/// Whether `area` is due: never checked, checked long ago, work left, above its mark, or the disk
/// is low. The clock is the wall clock, so the time a host was off counts.
pub(super) fn is_due(report: Option<&AreaReport>, disk_low: bool, now: SystemTime) -> bool {
    let Some((report, last)) = report.and_then(|r| Some((r, r.last_pass_at?))) else {
        return true;
    };
    // A clock set back must not stop the cleanup.
    let since = unix(now).checked_sub(last);
    let work = report.actionable_remaining() > 0;
    // Work that several passes could not do waits for the normal turn.
    let soon = work && report.consecutive_stalls < super::STALLED_AFTER;
    let wait = if disk_low || report.over_high_mark {
        LOW_DISK_DUE_AFTER
    } else {
        DUE_AFTER
    };
    since.is_none_or(|since| soon || since >= wait.as_secs())
}

impl Reclaimer {
    /// The passes that are due now, or a note that pressure held them back.
    pub(super) fn run_due(
        &self,
        gate: &Gate,
        now: SystemTime,
        stop: &dyn Fn() -> bool,
    ) -> Vec<Area> {
        let mut ran = Vec::new();
        for area in Area::ALL {
            if stop() {
                break;
            }
            let last = lock(&self.report).get(area.as_str()).cloned();
            if !is_due(last.as_ref(), gate.disk_low, now) {
                continue;
            }
            let last = last.unwrap_or_default();
            let must = gate.disk_low || last.over_high_mark || last.consecutive_skips >= MAX_HELD;
            let most = if gate.disk_low { MAX_HELD } else { MAX_BLOCKED };
            let is_blocked = gate.blocked && last.consecutive_skips < most;
            if is_blocked || (gate.busy && !must) {
                self.update(area.as_str(), |report| {
                    report.consecutive_skips = report.consecutive_skips.saturating_add(1);
                });
                continue;
            }
            let how = Pass {
                disk_low: gate.disk_low,
                asked: false,
            };
            self.pass(area, &gate.context, how, BUDGET, now, stop);
            ran.push(area);
        }
        ran
    }
}

/// Starts the loop, on systems whose lock files and open files the cleanup can read (Linux and macOS;
/// elsewhere it ends at once and nothing is removed by itself). `gate` is asked before each look and ends the loop with None (host gone or
/// shutting down).
pub fn spawn(
    reclaimer: Arc<Reclaimer>,
    mut gate: impl FnMut() -> Option<Gate> + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let first = reclaimer.clone();
        let _ = tokio::task::spawn_blocking(move || first.recover()).await;
        while cfg!(any(target_os = "linux", target_os = "macos")) {
            tokio::time::sleep(LOOK_EVERY).await;
            let Some(gate) = gate() else { return };
            let flag = Arc::new(AtomicBool::new(false));
            let _stop_on_abort = StopOnDrop(flag.clone());
            let reclaimer = reclaimer.clone();
            let ran = tokio::task::spawn_blocking(move || {
                reclaimer.run_due(&gate, SystemTime::now(), &|| flag.load(Ordering::SeqCst));
            });
            if ran.await.is_err() {
                tracing::warn!("a storage cleanup pass ended unexpectedly");
            }
        }
    })
}
