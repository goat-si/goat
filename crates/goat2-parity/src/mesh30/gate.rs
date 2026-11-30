//! The mesh-30 gates (PRD perf.md #14 "어떻게 잴지"): read the host's metrics, the spec's JSON and
//! the CPU samples, decide every gate, write RESULT.md and RESULT.json.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::cpu::{CpuReport, Role};
use super::metrics::{Counts, MetricsReport};

/// Phases whose renderer budget is gated (window return, focus burst, reconnect, overflow
/// catch-up, and the 10,000-card reset after an epoch change).
pub const GATED_PHASES: [&str; 6] = ["hidden", "return", "focus", "drop", "overflow", "epoch"];
/// Phases in which the client may not subscribe to any stream again (an overflow keeps the
/// socket, so the client has nothing to subscribe again there either).
pub const NO_RESUBSCRIBE_PHASES: [&str; 4] = ["hidden", "return", "focus", "overflow"];
/// Phases in which the client reconnects and must resume by cursor.
pub const RECONNECT_PHASES: [&str; 1] = ["drop"];
/// The send-queue overflow phase: caught up in place (PRD perf.md #6, owner 2026-11-29).
pub const OVERFLOW_PHASE: &str = "overflow";
/// Phases that must report `firstInteractionMs` (window return, focus burst).
pub const INTERACTION_PHASES: [&str; 2] = ["return", "focus"];
/// The only phase in which cards_reset is expected (after POST /epoch).
pub const EPOCH_PHASE: &str = "epoch";
pub const CPU_PHASE: &str = "hidden";
pub const CPU_MAX_PERCENT: f64 = 5.0;
/// A hidden window shorter than this, or with fewer samples, measures nothing.
pub const CPU_MIN_SECONDS: f64 = 2.0;
pub const CPU_MIN_SAMPLES: u64 = 3;
pub const LONGTASK_MS: f64 = 50.0;
pub const FIRST_INTERACTION_MAX_MS: f64 = 16.0;
pub const NOTIFICATION_REEVAL_MAX_MS: f64 = 16.0;
/// The 10,000-card reset after an epoch change must render within this (owner 2026-11-29).
pub const RESET_RENDER_MAX_MS: f64 = 50.0;
/// The workload PRD perf.md #14 asks for; the gate checks the host ran it, never trusts a smaller one.
pub const MESH_MACHINES: usize = 30;
pub const MESH_CARDS: usize = 10_000;
pub const MESH_CHURN_PCT_PER_SECOND: f64 = 5.0;
/// Phases that must see live churn (cards streamed while measured).
pub const STREAMING_PHASES: [&str; 4] = ["hidden", "return", "focus", "overflow"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gate {
    pub name: String,
    pub pass: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evaluation {
    pub pass: bool,
    pub gates: Vec<Gate>,
    /// Numbers for the report (not gated).
    pub numbers: Value,
}

struct Gates(Vec<Gate>);

impl Gates {
    fn add(&mut self, name: impl Into<String>, pass: bool, detail: impl Into<String>) {
        self.0.push(Gate {
            name: name.into(),
            pass,
            detail: detail.into(),
        });
    }
}

/// Spec phases with the same name are taken together.
fn spec_phases<'a>(spec: &'a Value, name: &str) -> Vec<&'a Value> {
    spec.get("phases")
        .and_then(Value::as_array)
        .map(|phases| {
            phases
                .iter()
                .filter(|p| p.get("name").and_then(Value::as_str) == Some(name))
                .collect()
        })
        .unwrap_or_default()
}

fn metric_phases(m: &MetricsReport, name: &str) -> Counts {
    let mut sum = Counts::default();
    for p in m.phases.iter().filter(|p| p.name == name) {
        add_counts(&mut sum, &p.counts);
    }
    sum
}

fn add_counts(sum: &mut Counts, c: &Counts) {
    sum.subscribe_cards += c.subscribe_cards;
    sum.subscribe_cards_without_cursor += c.subscribe_cards_without_cursor;
    sum.subscribe_cards_full += c.subscribe_cards_full;
    sum.subscribe_cards_resume += c.subscribe_cards_resume;
    sum.subscribe_cards_reset += c.subscribe_cards_reset;
    sum.subscribe_thread += c.subscribe_thread;
    sum.subscribe_thread_repeat += c.subscribe_thread_repeat;
    sum.subscribe_other += c.subscribe_other;
    sum.catch_ups += c.catch_ups;
    sum.catch_up_cards += c.catch_up_cards;
    sum.catch_up_largest = sum.catch_up_largest.max(c.catch_up_largest);
    sum.catch_up_resets += c.catch_up_resets;
    sum.catch_up_cursor_mismatches += c.catch_up_cursor_mismatches;
    sum.catch_up_content_mismatches += c.catch_up_content_mismatches;
    sum.catch_up_unbatched += c.catch_up_unbatched;
    sum.overflow_requests += c.overflow_requests;
    sum.overflow_unanswered += c.overflow_unanswered;
    sum.reset_push_largest = sum.reset_push_largest.max(c.reset_push_largest);
    sum.frames_discarded += c.frames_discarded;
    sum.churn_ticks += c.churn_ticks;
    sum.churn_cards += c.churn_cards;
    sum.batches += c.batches;
    sum.batched_cards += c.batched_cards;
    sum.live_pushes += c.live_pushes;
    sum.live_cards += c.live_cards;
    sum.cards_reset += c.cards_reset;
    sum.frames_sent += c.frames_sent;
    sum.cards_sent += c.cards_sent;
    sum.pushes += c.pushes;
    sum.connects += c.connects;
    sum.closes += c.closes;
    sum.controls.extend(c.controls.iter().cloned());
}

fn has_metric_phase(m: &MetricsReport, name: &str) -> bool {
    m.phases.iter().any(|p| p.name == name)
}

/// Rebuild the host's report from its own event log and phase marks; the report counts only if
/// every summary in it is what the log gives.
pub fn rebuild(m: &MetricsReport) -> Result<MetricsReport, String> {
    let log = super::metrics::Metrics::from_log(
        m.events.clone(),
        m.marks.clone(),
        m.events_dropped,
        m.churn.clone(),
    );
    let r = log.report(m.started_at, m.now, m.ready, m.world.clone());
    // The report's own times must hold its log: started before the first event, read after the
    // last (an early "now" would shorten the last phase and lower its floors).
    let first = m.events.iter().map(|e| e.at).fold(f64::INFINITY, f64::min);
    let last = m
        .events
        .iter()
        .map(|e| e.at)
        .fold(f64::NEG_INFINITY, f64::max);
    if !(m.started_at.is_finite() && m.now.is_finite())
        || (!m.events.is_empty() && (m.started_at > first || m.now < last))
        || m.marks.iter().any(|k| !k.at.is_finite() || k.at > m.now)
    {
        return Err(format!(
            "the report's times (started {}, now {}) do not hold its log (events {first} to {last}) and marks",
            m.started_at, m.now
        ));
    }
    if r == *m {
        return Ok(r);
    }
    let mut differ = Vec::new();
    if r.marks != m.marks {
        differ.push("phase marks (order)");
    }
    if r.unmarked != m.unmarked {
        differ.push("unmarked");
    }
    if r.phases != m.phases {
        differ.push("phases");
    }
    if r.totals != m.totals {
        differ.push("totals");
    }
    if r.connections != m.connections {
        differ.push("connections");
    }
    if r.controls != m.controls {
        differ.push("controls");
    }
    if r.current_phase != m.current_phase {
        differ.push("currentPhase");
    }
    Err(format!(
        "the report's {} differ from what its event log gives",
        differ.join(", ")
    ))
}

/// The gates. The host's report is rebuilt from its event log first and used only if it matches.
pub fn evaluate(
    metrics: Option<&MetricsReport>,
    spec: Option<&Value>,
    cpu: Option<&CpuReport>,
    spec_exit: Option<i32>,
) -> Evaluation {
    let rebuilt = metrics.map(rebuild);
    let verified = match &rebuilt {
        Some(Ok(r)) => Some(r),
        _ => None,
    };
    let mut e = evaluate_verified(verified, spec, cpu, spec_exit);
    if let Some(result) = &rebuilt {
        e.gates.insert(
            1,
            Gate {
                name: "host metrics match their event log".to_owned(),
                pass: result.is_ok(),
                detail: match result {
                    Ok(r) => format!("{} events, {} phase marks", r.events.len(), r.marks.len()),
                    Err(why) => why.clone(),
                },
            },
        );
        e.pass = e.gates.iter().all(|g| g.pass);
    }
    e
}

/// The gates over a host report already rebuilt from its event log (see [`evaluate`]).
pub fn evaluate_verified(
    metrics: Option<&MetricsReport>,
    spec: Option<&Value>,
    cpu: Option<&CpuReport>,
    spec_exit: Option<i32>,
) -> Evaluation {
    let mut g = Gates(Vec::new());
    match spec_exit {
        Some(code) => g.add("Playwright spec exit", code == 0, format!("exit {code}")),
        None => g.add("Playwright spec exit", false, "not given"),
    }
    spec_gates(&mut g, spec, Some(MESH_CARDS as u64));
    spec_matches_host(&mut g, spec, metrics);
    metrics_gates(&mut g, metrics);
    cpu_gates(&mut g, cpu, metrics);
    let numbers = numbers(metrics, cpu);
    Evaluation {
        pass: g.0.iter().all(|x| x.pass),
        gates: g.0,
        numbers,
    }
}

/// Each spec entry of a gated phase carries the `at` it posted with POST /phase, and the spec's
/// entries and the host's marks of that phase match one to one: every occurrence the host
/// measured has exactly one spec entry, and no spec entry stands for a window the host never saw.
fn spec_matches_host(g: &mut Gates, spec: Option<&Value>, metrics: Option<&MetricsReport>) {
    let name = "spec phases match the host's phase marks";
    let (Some(spec), Some(m)) = (spec, metrics) else {
        g.add(
            name,
            false,
            "needs both the spec's JSON and the host metrics",
        );
        return;
    };
    let mut problems = Vec::new();
    for phase in GATED_PHASES {
        let mut spec_at = Vec::new();
        for (i, p) in spec_phases(spec, phase).iter().enumerate() {
            match p
                .get("at")
                .and_then(Value::as_f64)
                .filter(|a| a.is_finite())
            {
                Some(at) => spec_at.push(at),
                None => problems.push(format!("{phase} entry {i} has no at")),
            }
        }
        let mut host_at: Vec<f64> = m
            .marks
            .iter()
            .filter(|k| k.name == phase)
            .map(|k| k.at)
            .collect();
        spec_at.sort_by(f64::total_cmp);
        host_at.sort_by(f64::total_cmp);
        if spec_at != host_at {
            problems.push(format!(
                "{phase}: spec entries at {spec_at:?}, host marks at {host_at:?}"
            ));
        }
    }
    g.add(
        name,
        problems.is_empty(),
        if problems.is_empty() {
            "every gated phase occurrence matched by its at".to_owned()
        } else {
            problems.join("; ")
        },
    );
}

/// A finite, non-negative number of milliseconds, or why not. An absent field is `None`; an
/// explicit `null` is reported, so it is malformed like any other non-number.
fn millis(v: Option<&Value>) -> Result<Option<f64>, &'static str> {
    match v {
        None => Ok(None),
        Some(v) => match v.as_f64() {
            Some(ms) if ms.is_finite() && ms >= 0.0 => Ok(Some(ms)),
            _ => Err("not a non-negative number"),
        },
    }
}

/// A measured delay that must be present in every entry of the phase and within `max`.
fn delay_gate(g: &mut Gates, phases: &[&Value], name: &str, field: &str, label: &str, max: f64) {
    let gate = format!("{label} <= {max} ms in {name}");
    let mut seen = Vec::new();
    for (i, p) in phases.iter().enumerate() {
        match millis(p.get(field)) {
            Ok(Some(ms)) => seen.push(ms),
            Ok(None) => {
                g.add(gate, false, format!("entry {i} has no {field}"));
                return;
            }
            Err(why) => {
                g.add(gate, false, format!("entry {i}: {field} {why}"));
                return;
            }
        }
    }
    let worst = seen.iter().copied().fold(0.0, f64::max);
    let list = seen
        .iter()
        .map(|ms| format!("{ms:.1} ms"))
        .collect::<Vec<_>>()
        .join(", ");
    g.add(gate, worst <= max, list);
}

fn spec_gates(g: &mut Gates, spec: Option<&Value>, world_cards: Option<u64>) {
    let Some(spec) = spec else {
        g.add(
            "spec result",
            false,
            "the spec wrote no readable JSON to MESH30_OUT",
        );
        return;
    };
    // Entries of phases the gate does not otherwise judge (boot, or any other name): a delay they
    // report must still be a valid number within its budget.
    let mut stray = Vec::new();
    if let Some(all) = spec.get("phases").and_then(Value::as_array) {
        for (i, p) in all.iter().enumerate() {
            let name = p.get("name").and_then(Value::as_str).unwrap_or("(no name)");
            if GATED_PHASES.contains(&name) {
                continue;
            }
            for (field, max) in [
                ("firstInteractionMs", FIRST_INTERACTION_MAX_MS),
                ("firstTaskMs", FIRST_INTERACTION_MAX_MS),
                ("notificationReevalMs", NOTIFICATION_REEVAL_MAX_MS),
            ] {
                match millis(p.get(field)) {
                    Ok(Some(ms)) if ms > max => stray.push(format!(
                        "phases[{i}] ({name}) {field} {ms:.1} ms over budget"
                    )),
                    Ok(_) => {}
                    Err(why) => stray.push(format!("phases[{i}] ({name}) {field} {why}")),
                }
            }
        }
    }
    g.add(
        "delays reported outside the gated phases",
        stray.is_empty(),
        if stray.is_empty() {
            "none malformed or over budget".to_owned()
        } else {
            stray.join(", ")
        },
    );
    for name in GATED_PHASES {
        let phases = spec_phases(spec, name);
        if phases.is_empty() {
            g.add(
                format!("spec phase {name}"),
                false,
                "missing from the spec's JSON",
            );
            continue;
        }
        let mut long = Vec::new();
        let mut banners = 0u64;
        let mut malformed = Vec::new();
        for (i, p) in phases.iter().enumerate() {
            match p.get("longtasks").and_then(Value::as_array) {
                Some(tasks) => {
                    for (j, t) in tasks.iter().enumerate() {
                        match millis(t.get("duration")) {
                            Ok(Some(d)) => {
                                if d >= LONGTASK_MS {
                                    long.push(d);
                                }
                            }
                            _ => malformed.push(format!("entry {i} longtasks[{j}].duration")),
                        }
                    }
                }
                None => malformed.push(format!("entry {i} longtasks")),
            }
            match p.get("notificationBanners").and_then(Value::as_u64) {
                Some(n) => banners += n,
                None => malformed.push(format!("entry {i} notificationBanners")),
            }
            // Optional elsewhere, but never malformed or over budget where it is reported.
            for (field, required_in, max) in [
                (
                    "firstInteractionMs",
                    &INTERACTION_PHASES[..],
                    FIRST_INTERACTION_MAX_MS,
                ),
                (
                    "firstTaskMs",
                    &INTERACTION_PHASES[..],
                    FIRST_INTERACTION_MAX_MS,
                ),
                (
                    "notificationReevalMs",
                    &RECONNECT_PHASES[..],
                    NOTIFICATION_REEVAL_MAX_MS,
                ),
            ] {
                if required_in.contains(&name) {
                    continue;
                }
                match millis(p.get(field)) {
                    Ok(Some(ms)) if ms > max => {
                        malformed.push(format!("entry {i} {field} {ms:.1} ms over budget"))
                    }
                    Ok(_) => {}
                    Err(_) => malformed.push(format!("entry {i} {field}")),
                }
            }
        }
        if !malformed.is_empty() {
            g.add(
                format!("spec phase {name}"),
                false,
                format!("missing or malformed: {}", malformed.join(", ")),
            );
            continue;
        }
        let worst = long.iter().copied().fold(0.0, f64::max);
        g.add(
            format!("longtasks >= {LONGTASK_MS} ms in {name}"),
            long.is_empty(),
            if long.is_empty() {
                "0".to_owned()
            } else {
                format!("{} (longest {worst:.1} ms)", long.len())
            },
        );
        g.add(
            format!("notification banners in {name}"),
            banners == 0,
            banners.to_string(),
        );
        if name == CPU_PHASE {
            let states: Vec<String> = phases
                .iter()
                .map(|p| {
                    p.get("visibilityState")
                        .and_then(Value::as_str)
                        .unwrap_or("(none)")
                        .to_owned()
                })
                .collect();
            g.add(
                format!("{name}: the page saw visibilityState hidden"),
                states.iter().all(|s| s == "hidden"),
                states.join(", "),
            );
        }
        if INTERACTION_PHASES.contains(&name) {
            delay_gate(
                g,
                &phases,
                name,
                "firstInteractionMs",
                "first interaction",
                FIRST_INTERACTION_MAX_MS,
            );
            // The page's first task once the window shows or the burst starts: return work a key press
            // can miss (lane F, goat2 2b469419404) still has to finish within the same 16 ms.
            delay_gate(
                g,
                &phases,
                name,
                "firstTaskMs",
                "first task",
                FIRST_INTERACTION_MAX_MS,
            );
        }
        if RECONNECT_PHASES.contains(&name) {
            delay_gate(
                g,
                &phases,
                name,
                "notificationReevalMs",
                "notification re-evaluation",
                NOTIFICATION_REEVAL_MAX_MS,
            );
        }
        if name == EPOCH_PHASE {
            // The renderer's side of the reset: how long it took and how many cards it showed.
            delay_gate(
                g,
                &phases,
                name,
                "resetRenderMs",
                "cards_reset render",
                RESET_RENDER_MAX_MS,
            );
            let shown: Vec<Option<u64>> = phases
                .iter()
                .map(|p| p.get("cardsAfterReset").and_then(Value::as_u64))
                .collect();
            let pass = shown
                .iter()
                .all(|n| matches!((n, world_cards), (Some(n), Some(w)) if *n == w));
            g.add(
                "epoch: the app showed every card after the reset",
                pass,
                format!(
                    "cardsAfterReset {} of {}",
                    shown
                        .iter()
                        .map(|n| n.map_or("(none)".to_owned(), |n| n.to_string()))
                        .collect::<Vec<_>>()
                        .join(", "),
                    world_cards.map_or("(no host metrics)".to_owned(), |w| w.to_string())
                ),
            );
        }
    }
}

fn metrics_gates(g: &mut Gates, metrics: Option<&MetricsReport>) {
    let Some(m) = metrics else {
        g.add("host metrics", false, "GET /metrics gave no readable JSON");
        return;
    };
    g.add(
        "host metrics complete",
        m.events_dropped == 0,
        format!("events dropped: {}", m.events_dropped),
    );
    workload_gate(g, m);
    for name in GATED_PHASES {
        if !has_metric_phase(m, name) {
            g.add(
                format!("host phase {name}"),
                false,
                "never marked with POST /phase",
            );
        }
    }
    for name in NO_RESUBSCRIBE_PHASES
        .into_iter()
        .filter(|n| has_metric_phase(m, n))
    {
        let c = metric_phases(m, name);
        g.add(
            format!("no stream re-subscription in {name}"),
            c.subscribe_cards == 0 && c.subscribe_other == 0 && c.subscribe_thread_repeat == 0,
            format!(
                "subscribe_cards {}, other subscribe_* {}, subscribe_thread to an already subscribed thread {} (subscribe_thread {})",
                c.subscribe_cards, c.subscribe_other, c.subscribe_thread_repeat, c.subscribe_thread
            ),
        );
    }
    for name in RECONNECT_PHASES
        .into_iter()
        .filter(|n| has_metric_phase(m, n))
    {
        let c = metric_phases(m, name);
        let called = c.controls.iter().any(|a| a == name);
        let (reconnected, how) = reconnect_resumed(m, name);
        let pass = called
            && reconnected
            && c.subscribe_cards > 0
            && c.subscribe_cards_without_cursor == 0
            && c.subscribe_cards_resume == c.subscribe_cards
            && c.cards_reset == 0;
        g.add(
            format!("{name}: reconnect resumes by cursor, no cards_reset"),
            pass,
            format!(
                "POST /{name} {}, {how}, subscribe_cards {} (without cursor {}, resumed {}), cards_reset {}, controls [{}]",
                if called { "called" } else { "not called" },
                c.subscribe_cards,
                c.subscribe_cards_without_cursor,
                c.subscribe_cards_resume,
                c.cards_reset,
                c.controls.join(", ")
            ),
        );
    }
    if has_metric_phase(m, OVERFLOW_PHASE) {
        let c = metric_phases(m, OVERFLOW_PHASE);
        let called = c.controls.iter().any(|a| a == OVERFLOW_PHASE);
        let total = MESH_CARDS as u64;
        let pass = called
            && c.overflow_requests > 0
            && c.overflow_unanswered == 0
            && m.totals.catch_up_cursor_mismatches == 0
            && m.totals.catch_up_content_mismatches == 0
            && m.totals.catch_up_unbatched == 0
            && c.catch_ups > 0
            && c.catch_up_resets == 0
            && c.cards_reset == 0
            && c.closes == 0
            && c.connects == 0
            && c.catch_up_largest <= total;
        g.add(
            "overflow: caught up in place from the cursor, no cards_reset, no disconnect",
            pass,
            format!(
                "POST /overflow {}, overflows {} (unanswered {}), delivered catch-ups {} (cards {}, largest {} of {total}, with cards_reset {}), over the whole run catch-ups not from the delivered cursor {}, not exactly the changed cards {}, not one push {}, frames dropped {}, cards_reset {}, closes {}, connects {}",
                if called { "called" } else { "not called" },
                c.overflow_requests,
                c.overflow_unanswered,
                c.catch_ups,
                c.catch_up_cards,
                c.catch_up_largest,
                c.catch_up_resets,
                m.totals.catch_up_cursor_mismatches,
                m.totals.catch_up_content_mismatches,
                m.totals.catch_up_unbatched,
                c.frames_discarded,
                c.cards_reset,
                c.closes,
                c.connects
            ),
        );
    }
    let mut outside = m.unmarked.cards_reset;
    for p in m.phases.iter().filter(|p| p.name != EPOCH_PHASE) {
        outside += p.counts.cards_reset;
    }
    g.add(
        "cards_reset only after POST /epoch",
        outside == 0,
        format!("cards_reset outside the epoch phase: {outside}"),
    );
    if has_metric_phase(m, EPOCH_PHASE) {
        let c = metric_phases(m, EPOCH_PHASE);
        let called = c.controls.iter().any(|a| a == "epoch");
        let total = MESH_CARDS as u64;
        g.add(
            "epoch: cards_reset with every card on the next subscribe",
            called
                && c.cards_reset > 0
                && c.subscribe_cards_reset > 0
                && c.reset_push_largest >= total,
            format!(
                "POST /epoch {}, subscribe_cards answered with reset {}, cards_reset {}, largest written reset push {} of {total} cards",
                if called { "called" } else { "not called" },
                c.subscribe_cards_reset,
                c.cards_reset,
                c.reset_push_largest
            ),
        );
    }
}

/// The host ran the PRD workload (perf.md #14): ready, 30 machines, 10,000 cards, churn of 5% of the
/// cards per second in 16-50 ms batches, the churn totals equal to the sum of the windows' events, and
/// every streaming window running that churn itself.
fn workload_gate(g: &mut Gates, m: &MetricsReport) {
    let w = &m.world;
    let c = &m.churn;
    let per_second = MESH_CARDS as f64 * MESH_CHURN_PCT_PER_SECOND / 100.0;
    let configured_per_second = if c.every_ms > 0 {
        c.cards_per_period as f64 * 1000.0 / c.every_ms as f64
    } else {
        0.0
    };
    let configured_pct = configured_per_second / MESH_CARDS as f64 * 100.0;
    let mut problems = Vec::new();
    let ready_in_log = m.events.iter().any(|e| {
        matches!(&e.kind, super::metrics::EventKind::Control { action, .. } if action == "ready")
    });
    if !m.ready || !ready_in_log {
        problems.push(format!(
            "the host was not ready (flag {}, ready in the log {ready_in_log})",
            m.ready
        ));
    }
    if w.machines != MESH_MACHINES || w.cards != MESH_CARDS {
        problems.push(format!("world {} machines, {} cards", w.machines, w.cards));
    }
    if configured_pct < MESH_CHURN_PCT_PER_SECOND {
        problems.push(format!("churn configured at {configured_pct:.1}%/s"));
    }
    if !super::batch::BATCH_MS_RANGE.contains(&c.batch_ms) {
        problems.push(format!("batch window {} ms", c.batch_ms));
    }
    // The configured window must be what the log shows: a window never closes early, and timers
    // may run late, so the median batch (first change to publication) lies within
    // [batch_ms - 1, batch_ms + 10] ms.
    let configured = c.batch_ms as f64;
    if c.batches == 0
        || c.batch_window_median_ms < configured - 1.0
        || c.batch_window_median_ms > configured + 10.0
    {
        problems.push(format!(
            "batch window {} ms configured, {:.1} ms observed (median of {} batches)",
            c.batch_ms, c.batch_window_median_ms, c.batches
        ));
    }
    // The churn totals must be the sum of what each window saw.
    let mut sum = m.unmarked.clone();
    for p in &m.phases {
        add_counts(&mut sum, &p.counts);
    }
    if (
        sum.churn_ticks,
        sum.churn_cards,
        sum.batches,
        sum.batched_cards,
    ) != (c.ticks, c.cards_changed, c.batches, c.batched_cards)
    {
        problems.push(format!(
            "churn totals (ticks {}, cards {}, batches {}, batched {}) differ from the phases' events (ticks {}, cards {}, batches {}, batched {})",
            c.ticks,
            c.cards_changed,
            c.batches,
            c.batched_cards,
            sum.churn_ticks,
            sum.churn_cards,
            sum.batches,
            sum.batched_cards
        ));
    }
    // Every measured window ran the workload itself: churn on from its start, at least 80% of
    // 5%/s changed and batched (less two machine reports for the window's edges), and live churn
    // written to the client.
    let mut windows = Vec::new();
    for p in m
        .phases
        .iter()
        .filter(|p| STREAMING_PHASES.contains(&p.name.as_str()))
    {
        let end = p.until.unwrap_or(m.now);
        let seconds = (end - p.at) / 1000.0;
        let k = &p.counts;
        let floor = 0.8 * per_second * seconds - 34.0;
        // Machine reports: 30 machines each report once per period (1 s at 5%/s), so at least
        // 80% of 30 per second, less two for the window's edges.
        let tick_floor = 0.8 * MESH_MACHINES as f64 * seconds - 2.0;
        let churn_off = !p.churn_on_at_start || k.controls.iter().any(|a| a == "churn off");
        // The churn must reach the client being measured: every connection that held a cards
        // subscription through the whole window gets the floor in live cards (plus, in the
        // overflow window, its catch-up), and there is at least one such connection.
        let held: Vec<u64> = m
            .connections
            .iter()
            .filter(|c| {
                c.connected_at <= p.at
                    && c.closed_at.is_none_or(|closed| closed >= end)
                    && c.subscribe_cards.iter().any(|s| s.at <= p.at)
            })
            .map(|c| c.id)
            .collect();
        let short: Vec<String> = held
            .iter()
            .filter_map(|id| {
                let got = p.delivered_by_connection.get(id).copied().unwrap_or(0);
                ((got as f64) < floor).then(|| format!("connection {id} got {got}"))
            })
            .collect();
        if seconds.is_nan()
            || seconds <= 0.0
            || churn_off
            || (k.churn_cards as f64) < floor
            || (k.churn_ticks as f64) < tick_floor
            || (k.batched_cards as f64) < floor
            || held.is_empty()
            || !short.is_empty()
        {
            problems.push(format!(
                "{} over {seconds:.2} s: churn {}, changed {}, machine reports {} (floor {:.0}), batched {}, cards delivered to {} subscribed connection(s), short: [{}] (floor {:.0})",
                p.name,
                if churn_off { "off" } else { "on" },
                k.churn_cards,
                k.churn_ticks,
                tick_floor.max(0.0),
                k.batched_cards,
                held.len(),
                short.join(", "),
                floor.max(0.0)
            ));
        }
        windows.push(format!(
            "{} {seconds:.1} s {:.0}/s",
            p.name,
            if seconds > 0.0 {
                k.churn_cards as f64 / seconds
            } else {
                0.0
            }
        ));
    }
    g.add(
        "workload: 30 machines, 10,000 cards, 5% churn per second",
        problems.is_empty(),
        if problems.is_empty() {
            format!(
                "{} cards every {} ms ({configured_pct:.1}%/s) in {} ms batches; changed per window: {}",
                c.cards_per_period,
                c.every_ms,
                c.batch_ms,
                windows.join(", ")
            )
        } else {
            problems.join("; ")
        },
    );
}

/// Whether every occurrence of a reconnect phase really dropped and came back: a connection closed
/// by the drop in the window, a new connection opened in it, and each new connection's first
/// subscribe_cards resuming from the last cursor delivered to a dropped connection.
fn reconnect_resumed(m: &MetricsReport, name: &str) -> (bool, String) {
    let mut last_delivered: HashMap<u64, &goat2_contracts::CardCursor> = HashMap::new();
    for e in &m.events {
        if let (Some(id), super::metrics::EventKind::CaughtUpDelivered { cursor, .. }) =
            (e.conn, &e.kind)
        {
            last_delivered.insert(id, cursor);
        }
    }
    let mut ok = true;
    let mut notes = Vec::new();
    for p in m.phases.iter().filter(|p| p.name == name) {
        let (start, end) = (p.at, p.until.unwrap_or(m.now));
        let inside = |t: f64| t >= start && t <= end;
        let dropped: Vec<&goat2_contracts::CardCursor> = m
            .connections
            .iter()
            .filter(|c| c.close_reason.as_deref() == Some(name) && c.closed_at.is_some_and(inside))
            .filter_map(|c| last_delivered.get(&c.id).copied())
            .collect();
        let new: Vec<_> = m
            .connections
            .iter()
            .filter(|c| inside(c.connected_at))
            .collect();
        let resumed = new
            .iter()
            .filter(|c| {
                c.subscribe_cards
                    .first()
                    .and_then(|s| s.after.as_ref())
                    .is_some_and(|after| dropped.contains(&after))
            })
            .count();
        if dropped.is_empty() || new.is_empty() || resumed != new.len() {
            ok = false;
        }
        notes.push(format!(
            "{} dropped with a delivered cursor, {} reconnected, {} resumed from it",
            dropped.len(),
            new.len(),
            resumed
        ));
    }
    (ok, notes.join("; "))
}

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
fn window_span(w: &super::cpu::WindowReport) -> f64 {
    (w.ended_at - w.started_at) / 1000.0
}

fn window_percent(w: &super::cpu::WindowReport, pick: &dyn Fn(Role) -> bool) -> f64 {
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
fn window_covers(w: &super::cpu::WindowReport, (start, end): (f64, f64)) -> bool {
    w.started_at >= start - 100.0
        && w.started_at <= start + 1000.0
        && w.ended_at >= end - 100.0
        && w.ended_at <= end + 1000.0
}

/// Why a hidden window is not evidence, or None: its duration must match its timestamps, and
/// every percentage must be what its process times give.
fn cpu_window_problem(cpu: &CpuReport, w: &super::cpu::WindowReport) -> Option<String> {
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

fn cpu_gates(g: &mut Gates, cpu: Option<&CpuReport>, metrics: Option<&MetricsReport>) {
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

fn numbers(metrics: Option<&MetricsReport>, cpu: Option<&CpuReport>) -> Value {
    let mut out = serde_json::Map::new();
    if let Some(m) = metrics {
        let seconds = ((m.now - m.started_at) / 1000.0).max(0.001);
        out.insert("hostSeconds".into(), seconds.into());
        out.insert(
            "batchesPerSecond".into(),
            (m.churn.batches as f64 / seconds).into(),
        );
        out.insert(
            "changedCardsPerSecond".into(),
            (m.churn.cards_changed as f64 / seconds).into(),
        );
        out.insert("largestBatch".into(), m.churn.largest_batch.into());
        out.insert("connections".into(), m.connections.len().into());
        out.insert("framesSent".into(), m.totals.frames_sent.into());
        out.insert("pushes".into(), m.totals.pushes.into());
    }
    if let Some(host) = cpu.and_then(|c| c.host.as_ref()) {
        out.insert("hostCpuPercent".into(), host.cpu_percent.into());
    }
    Value::Object(out)
}

/// RESULT.md for a run.
pub fn markdown(
    eval: &Evaluation,
    metrics: Option<&MetricsReport>,
    inputs: &[(&str, String)],
) -> String {
    let mut s = String::new();
    s.push_str("# mesh-30 RESULT\n\n");
    s.push_str(&format!(
        "**{}**: {} of {} gates passed (PRD perf.md #14).\n\n",
        if eval.pass { "PASS" } else { "FAIL" },
        eval.gates.iter().filter(|g| g.pass).count(),
        eval.gates.len()
    ));
    s.push_str("| gate | result | detail |\n|---|---|---|\n");
    for gate in &eval.gates {
        s.push_str(&format!(
            "| {} | {} | {} |\n",
            gate.name,
            if gate.pass { "pass" } else { "FAIL" },
            gate.detail.replace('|', "/")
        ));
    }
    if let Some(m) = metrics {
        s.push_str("\n## Host phases\n\n| phase | subscribe_cards (no cursor / resumed / reset) | subscribe_thread (repeat) | other subscribe_* | catch-ups (cards / largest / reset) | cards_reset | pushes | frames | cards | connects | closes | controls |\n|---|---|---|---|---|---|---|---|---|---|---|---|\n");
        for p in &m.phases {
            let c = &p.counts;
            s.push_str(&format!(
                "| {} | {} ({} / {} / {}) | {} ({}) | {} | {} ({} / {} / {}) | {} | {} | {} | {} | {} | {} | {} |\n",
                p.name,
                c.subscribe_cards,
                c.subscribe_cards_without_cursor,
                c.subscribe_cards_resume,
                c.subscribe_cards_reset,
                c.subscribe_thread,
                c.subscribe_thread_repeat,
                c.subscribe_other,
                c.catch_ups,
                c.catch_up_cards,
                c.catch_up_largest,
                c.catch_up_resets,
                c.cards_reset,
                c.pushes,
                c.frames_sent,
                c.cards_sent,
                c.connects,
                c.closes,
                c.controls.join(", ")
            ));
        }
    }
    s.push_str("\n## Numbers (not gated)\n\n```json\n");
    s.push_str(&serde_json::to_string_pretty(&eval.numbers).unwrap_or_default());
    s.push_str("\n```\n\n## Inputs\n\n");
    for (name, path) in inputs {
        s.push_str(&format!("- {name}: `{path}`\n"));
    }
    s
}
