//! The canonical turn-lifecycle scenarios replayed against every local provider GOAT 2 drives
//! besides Codex: each scenario's `providers.json` names one recording per provider, and the
//! GOAT 2 runner (`--provider`) answers the scenario's engine turns from it through a real
//! goat2-host with that provider's own driver. The steps and the host-level expectation are the
//! scenario's own, so every provider must produce the same trace as Codex.
use goat2_parity::{
    compare::compare,
    scenario::LoadedScenario,
    trace::{ObservedTrace, Outcome},
};
use std::path::PathBuf;

/// Completion, ordered queued input, stop, a host that stops under a running turn, and a queued
/// input cancelled or edited while a turn runs: the lifecycle every provider driver supports
/// (the steer scenarios are left out: a provider that cannot steer takes a steer as a queued
/// input, so the host-level trace differs by provider capability).
const SCENARIOS: &[&str] = &[
    "simple_turn",
    "followup_queued_in_order",
    "interrupt_ack_then_terminal",
    "restart_active_run_settles",
    "queue_cancel_while_active",
    "queue_edit_then_start",
];

/// The local providers besides Codex (which the scenarios' own recordings cover). OpenCode is not
/// here yet: its driver talks HTTP and SSE to an `opencode serve` process
/// (goat2-engine-opencode runtime/server.rs), which needs a replay server of its own rather than a
/// stdio replay like the others; it follows in its own change.
const PROVIDERS: &[&str] = &["claude", "cursor", "antigravity", "grok", "pi"];

/// Cells the replay cannot judge, each with the driver tests that cover it instead. Antigravity
/// and Grok restart the agent right after an interrupt (`restart_after_interrupt`), and whether
/// `session/cancel` goes out first depends on whether the prompt already settled (a settled
/// prompt gets none: goat2-engine-acp tests/grok.rs:566). The runner saw the cancel missing in 3 to
/// 4 runs of 10 with the trace still right, so a recording that requires the cancel flakes and one
/// that makes it optional would pass a driver that never sends it.
const DRIVER_TESTED: &[(&str, &str, &str)] = &[
    (
        "interrupt_ack_then_terminal",
        "antigravity",
        "crates/goat2-engine-acp/tests/antigravity.rs:2422",
    ),
    (
        "interrupt_ack_then_terminal",
        "grok",
        "crates/goat2-engine-acp/tests/grok.rs:776",
    ),
];

fn driver_tested(scenario: &str, provider: &str) -> bool {
    DRIVER_TESTED
        .iter()
        .any(|(s, p, _)| *s == scenario && *p == provider)
}

fn scenarios() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scenarios")
}

/// `GOAT2_PARITY_MATRIX_ONLY=<provider>[/<scenario>]` narrows a local run while a recording is
/// written; unset, every cell runs.
fn selected(provider: &str, scenario: &str) -> bool {
    match std::env::var("GOAT2_PARITY_MATRIX_ONLY") {
        Ok(only) if !only.is_empty() => match only.split_once('/') {
            Some((p, s)) => p == provider && s == scenario,
            None => only == provider,
        },
        _ => true,
    }
}

/// Every cell has a recording whose provenance and frames load as that scenario's provider
/// variant, and a driver-tested cell has none (no recording hides behind it): no host needed.
#[test]
fn every_cell_has_a_valid_provider_recording() {
    let mut problems = Vec::new();
    for scenario in SCENARIOS {
        for provider in PROVIDERS {
            let loaded = LoadedScenario::load_for_provider(&scenarios().join(scenario), provider);
            match (driver_tested(scenario, provider), loaded) {
                (false, Err(e)) => problems.push(format!("{scenario}/{provider}: {e}")),
                (true, Ok(_)) => problems.push(format!(
                    "{scenario}/{provider}: driver-tested, but a recording is listed"
                )),
                _ => {}
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

fn run(scenario: &str, provider: &str) -> Result<ObservedTrace, String> {
    let runner = PathBuf::from(env!("CARGO_BIN_EXE_goat2-parity-goat2-runner"));
    let out = std::env::temp_dir().join(format!(
        "goat2-provider-matrix-{}-{scenario}-{provider}.json",
        std::process::id()
    ));
    let status = std::process::Command::new(&runner)
        .arg("--scenario")
        .arg(scenarios().join(scenario))
        .arg("--provider")
        .arg(provider)
        .arg("--out")
        .arg(&out)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("runner exited with {status}"));
    }
    let bytes = std::fs::read(&out).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&out);
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

/// Every cell through a real goat2-host: the run ends cleanly, the provider's recording is
/// consumed whole with no outbound mismatch, and the trace matches the scenario's expectation.
#[test]
fn every_provider_produces_the_scenario_trace() {
    let runner = PathBuf::from(env!("CARGO_BIN_EXE_goat2-parity-goat2-runner"));
    assert!(
        runner.with_file_name("goat2-host").is_file(),
        "goat2-host is not built next to the runner: run cargo build -p goat2-host --bins first"
    );
    let mut failures = Vec::new();
    let mut ran = 0;
    for scenario in SCENARIOS {
        for provider in PROVIDERS {
            if !selected(provider, scenario) || driver_tested(scenario, provider) {
                continue;
            }
            ran += 1;
            let cell = format!("{scenario}/{provider}");
            let trace = match run(scenario, provider) {
                Ok(trace) => trace,
                Err(e) => {
                    failures.push(format!("{cell}: {e}"));
                    continue;
                }
            };
            if trace.outcome != Outcome::Ok {
                failures.push(format!("{cell}: outcome {:?}", trace.outcome));
                continue;
            }
            match trace.streams.get(*provider) {
                Some(stream) if stream.consumed_all => {}
                other => {
                    failures.push(format!("{cell}: recording not consumed: {other:?}"));
                    continue;
                }
            }
            match LoadedScenario::load_for_provider(&scenarios().join(scenario), provider) {
                Ok(loaded) => {
                    let report = compare(&loaded, &trace);
                    if !report.passed() {
                        failures.push(format!("{cell}: {report:?}"));
                    }
                }
                Err(e) => failures.push(format!("{cell}: {e}")),
            }
        }
    }
    assert!(ran > 0, "GOAT2_PARITY_MATRIX_ONLY selected no cell");
    assert!(
        failures.is_empty(),
        "{} of {ran} cells failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
