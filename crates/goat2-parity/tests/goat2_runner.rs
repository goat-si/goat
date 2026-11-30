//! The GOAT 2 runner drives a real goat2-host process (lane B's Codex driver, goat2 3debd307224)
//! with the fake codex replaying the scenario's v1 recording.
use goat2_parity::{
    compare::compare,
    scenario::LoadedScenario,
    trace::{ObservedTrace, Outcome},
};
use std::path::{Path, PathBuf};

fn run(scenario: &Path) -> Option<ObservedTrace> {
    run_with(scenario, &[])
}

/// One runner process over a scenario, with extra environment for it.
fn run_with(scenario: &Path, env: &[(&str, &str)]) -> Option<ObservedTrace> {
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let runner = PathBuf::from(env!("CARGO_BIN_EXE_goat2-parity-goat2-runner"));
    if !runner.with_file_name("goat2-host").is_file() {
        // A missing host must not turn these tests into silent passes (review on b62d034):
        // skipping needs an explicit opt-out.
        if std::env::var_os("GOAT2_PARITY_ALLOW_SKIP").is_some_and(|v| v == "1") {
            println!(
                "SKIPPED goat2 runner process test: no goat2-host (GOAT2_PARITY_ALLOW_SKIP=1)"
            );
            return None;
        }
        panic!(
            "goat2-host is not built next to the runner: run cargo build -p goat2-host --bins first (cargo test --workspace builds it), or set GOAT2_PARITY_ALLOW_SKIP=1 to skip"
        );
    }
    // Two tests may run one scenario at once: each run writes its own trace.
    let out = std::env::temp_dir().join(format!(
        "goat2-runner-test-{}-{}-{}.json",
        std::process::id(),
        RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        scenario.file_name().unwrap().to_string_lossy()
    ));
    let status = std::process::Command::new(&runner)
        .envs(env.iter().copied())
        .arg("--scenario")
        .arg(scenario)
        .arg("--out")
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    let trace = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    let _ = std::fs::remove_file(&out);
    Some(trace)
}

fn scenarios() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scenarios")
}

#[test]
fn simple_turn_passes_on_goat2() {
    let dir = scenarios().join("simple_turn");
    let Some(trace) = run(&dir) else { return };
    assert_eq!(trace.target, "goat2");
    assert_eq!(trace.outcome, Outcome::Ok, "{trace:?}");
    assert!(trace.streams["codex"].consumed_all, "{trace:?}");
    let report = compare(&LoadedScenario::load(&dir).unwrap(), &trace);
    assert!(report.passed(), "{report:?}");
}

/// A thread's lines that arrive after QUIET (a loaded host answering the subscription late) are
/// still waited for: the run must not end with no events (lane G Dev gate, 8e214cbc2928:
/// simple_turn and a_wrong_prompt ended with events [] and the recording half consumed).
#[test]
fn a_late_subscription_still_sees_the_whole_turn() {
    let dir = scenarios().join("simple_turn");
    let Some(trace) = run_with(&dir, &[("GOAT2_PARITY_SUBSCRIBE_DELAY_MS", "1500")]) else {
        return;
    };
    assert_eq!(trace.outcome, Outcome::Ok, "{trace:?}");
    assert!(trace.streams["codex"].consumed_all, "{trace:?}");
    let report = compare(&LoadedScenario::load(&dir).unwrap(), &trace);
    assert!(report.passed(), "{report:?}");
}

/// A prompt that differs from the recorded one reaches the fake as a different turn/start text:
/// the stream report names it and the comparison fails.
#[test]
fn a_wrong_prompt_fails_on_goat2() {
    let src = scenarios().join("simple_turn");
    let dir = std::env::temp_dir().join(format!("goat2-runner-wrong-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("transcripts")).unwrap();
    std::fs::copy(
        src.join("transcripts/codex.ndjson"),
        dir.join("transcripts/codex.ndjson"),
    )
    .unwrap();
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(src.join("scenario.json")).unwrap()).unwrap();
    json["steps"][0]["text"] = "Respond with the following text: something else".into();
    std::fs::write(
        dir.join("scenario.json"),
        serde_json::to_vec(&json).unwrap(),
    )
    .unwrap();
    let trace = run(&dir);
    let loaded = LoadedScenario::load(&dir).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let Some(trace) = trace else { return };
    assert!(
        trace.streams["codex"]
            .outbound_mismatches
            .iter()
            .any(|m| m.contains("text differs")),
        "{trace:?}"
    );
    assert!(!compare(&loaded, &trace).passed());
}

/// Two side chats of one main thread through the real host: no engine, no recording; the
/// cascade's shared stamp and order come from the host's card order.
#[test]
fn side_chat_archive_cascade_passes_on_goat2() {
    let dir = scenarios().join("side_chat_archive_cascade");
    let Some(trace) = run(&dir) else { return };
    assert_eq!(trace.outcome, Outcome::Ok, "{trace:?}");
    assert!(trace.streams.is_empty(), "{trace:?}");
    let report = compare(&LoadedScenario::load(&dir).unwrap(), &trace);
    assert!(report.passed(), "{report:?}");
}

/// Side chat starts through the real host: the refusals leave no thread, and the side chats that
/// start inherit the main thread's provider, model, runtime mode and workspace.
#[test]
fn side_chat_create_guards_passes_on_goat2() {
    let dir = scenarios().join("side_chat_create_guards");
    let Some(trace) = run(&dir) else { return };
    assert_eq!(trace.outcome, Outcome::Ok, "{trace:?}");
    assert!(trace.streams.is_empty(), "{trace:?}");
    let report = compare(&LoadedScenario::load(&dir).unwrap(), &trace);
    assert!(report.passed(), "{report:?}");
}

/// Terminal frames through the real host: every bound refuses before the terminal core (the
/// runner's core program does not exist), each error frame names its terminal, and the frames that
/// pass the bounds are refused only for the unknown terminal and the missing folder.
#[test]
fn terminal_frame_bounds_passes_on_goat2() {
    let dir = scenarios().join("terminal_frame_bounds");
    let Some(trace) = run(&dir) else { return };
    assert_eq!(trace.outcome, Outcome::Ok, "{trace:?}");
    let report = compare(&LoadedScenario::load(&dir).unwrap(), &trace);
    assert!(report.passed(), "{report:?}");
}
