//! The hidden-window CPU gate: which sampled windows are evidence, and what they add up to.

use super::*;
use crate::mesh30::cpu::WindowReport;

/// Name of the CPU gate (PRD perf.md: hidden-window streaming CPU, renderer + main + host).
pub fn cpu_gate_name() -> String {
    format!("hidden streaming CPU (renderer + browser) <= {CPU_MAX_PERCENT}%")
}

/// The processes the phase 1 CPU budget counts: every Chromium process (renderers, main, GPU,
/// utility). The fake host's own CPU is sampled and reported but not gated: it says nothing
/// about goat2-host, and phase 2 gates the real host's share with the rest.
fn gated_role(r: Role) -> bool {
    matches!(r, Role::Renderer | Role::Browser | Role::BrowserMain)
}

/// Percent of one core from the sampled process times, for the roles `pick` accepts.
/// A window's length from its timestamps; the gate's only denominator and duration.
fn window_span(w: &WindowReport) -> f64 {
    (w.ended_at - w.started_at) / 1000.0
}

fn window_percent(w: &WindowReport, pick: &dyn Fn(Role) -> bool) -> f64 {
    let secs: f64 = w
        .processes
        .iter()
        .filter(|p| pick(p.role))
        .map(|p| p.cpu_seconds)
        .sum();
    secs / window_span(w) * 100.0
}

/// Whether a window covers the host's hidden phase `(start, end)`: the sampler opens on its
/// first sample in the phase and closes on its first sample after it.
fn window_covers(w: &WindowReport, (start, end): (f64, f64)) -> bool {
    w.started_at >= start - 100.0
        && w.started_at <= start + 1000.0
        && w.ended_at >= end - 100.0
        && w.ended_at <= end + 1000.0
}

/// Why a hidden window is not evidence, or None: its duration must match its timestamps, and
/// every percentage must be what its process times give.
fn cpu_window_problem(cpu: &CpuReport, w: &WindowReport) -> Option<String> {
    let span = window_span(w);
    if !(w.seconds.is_finite() && w.started_at.is_finite() && w.ended_at.is_finite()) || span <= 0.0
    {
        return Some("a hidden window has no valid start and end".to_owned());
    }
    // The sampler stamps both at the same instants, so they agree to well under 50 ms; the gate
    // still divides by the timestamps only.
    if (w.seconds - span).abs() > 0.05 {
        return Some(format!(
            "a hidden window says {:.2} s but its timestamps span {span:.2} s",
            w.seconds
        ));
    }
    if span < CPU_MIN_SECONDS || w.samples < CPU_MIN_SAMPLES {
        return Some(format!(
            "a hidden window lasted {:.2} s with {} samples (at least {CPU_MIN_SECONDS} s and {CPU_MIN_SAMPLES} samples)",
            span, w.samples
        ));
    }
    if w.processes
        .iter()
        .any(|p| !(p.cpu_seconds.is_finite() && p.cpu_seconds >= 0.0))
    {
        return Some("a hidden window has a process with invalid CPU time".to_owned());
    }
    for (label, reported, pick) in [
        ("total", w.cpu_percent, &(|_| true) as &dyn Fn(Role) -> bool),
        ("renderer", w.renderer_cpu_percent, &|r| r == Role::Renderer),
        ("browser", w.browser_cpu_percent, &|r| {
            matches!(r, Role::Browser | Role::BrowserMain)
        }),
        ("host", w.host_cpu_percent, &|r| r == Role::Host),
    ] {
        let derived = window_percent(w, pick);
        if (derived - reported).abs() > 0.05 {
            return Some(format!(
                "a hidden window reports {label} {reported:.2}% but its process times give {derived:.2}%"
            ));
        }
    }
    let has = |role: Role| w.processes.iter().any(|p| p.role == role);
    if !has(Role::Renderer) {
        return Some(
            "a hidden window found no renderer process under the Playwright run".to_owned(),
        );
    }
    if !has(Role::BrowserMain) {
        return Some(
            "a hidden window found no browser main process under the Playwright run".to_owned(),
        );
    }
    let Some(host_pid) = cpu.host_pid else {
        return Some("the CPU report names no host process".to_owned());
    };
    if !w
        .processes
        .iter()
        .any(|p| p.role == Role::Host && p.pid == host_pid)
    {
        return Some(format!(
            "a hidden window did not sample the named host process (pid {host_pid})"
        ));
    }
    if w.processes
        .iter()
        .any(|p| p.role == Role::Host && p.pid != host_pid)
    {
        return Some(
            "a hidden window marks a process other than the named host as the host".to_owned(),
        );
    }
    None
}

pub(super) fn cpu_gates(g: &mut Gates, cpu: Option<&CpuReport>, metrics: Option<&MetricsReport>) {
    let name = cpu_gate_name();
    let Some(cpu) = cpu else {
        g.add(name, false, "no CPU samples");
        return;
    };
    if !cpu.complete {
        g.add(
            name,
            false,
            "the CPU sampler did not finish (its report is partial)",
        );
        return;
    }
    let Some(m) = metrics else {
        g.add(name, false, "no host metrics to place the CPU windows in");
        return;
    };
    let hidden: Vec<(f64, f64)> = m
        .phases
        .iter()
        .filter(|p| p.name == CPU_PHASE)
        .map(|p| (p.at, p.until.unwrap_or(m.now)))
        .collect();
    let windows: Vec<_> = cpu
        .windows
        .iter()
        .filter(|w| w.phase == CPU_PHASE)
        .collect();
    if windows.is_empty() || windows.len() != hidden.len() {
        g.add(
            name,
            false,
            format!(
                "{} hidden windows sampled for {} hidden phases",
                windows.len(),
                hidden.len()
            ),
        );
        return;
    }
    // One window per hidden phase, each window used once.
    let mut used = vec![false; windows.len()];
    for &phase in &hidden {
        let Some(i) = (0..windows.len()).find(|&i| !used[i] && window_covers(windows[i], phase))
        else {
            g.add(
                name,
                false,
                format!(
                    "the hidden phase from {:.0} to {:.0} has no CPU window of its own",
                    phase.0, phase.1
                ),
            );
            return;
        };
        used[i] = true;
    }
    for w in &windows {
        if let Some(problem) = cpu_window_problem(cpu, w) {
            g.add(name, false, problem);
            return;
        }
    }
    let worst = windows
        .iter()
        .map(|w| window_percent(w, &gated_role))
        .fold(0.0, f64::max);
    let list = windows
        .iter()
        .map(|w| {
            format!(
                "{:.2}% over {:.1} s, {} samples (renderer {:.2}%, browser {:.2}%; fake host {:.2}%, not gated)",
                window_percent(w, &gated_role),
                window_span(w),
                w.samples,
                window_percent(w, &|r| r == Role::Renderer),
                window_percent(w, &|r| matches!(r, Role::Browser | Role::BrowserMain)),
                window_percent(w, &|r| r == Role::Host)
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    g.add(name, worst <= CPU_MAX_PERCENT, list);
}
