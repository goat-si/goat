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

/// Whether goat2-host is built next to the runner; without it the test panics unless skipping
/// was asked for.
fn host_built() -> bool {
    let runner = PathBuf::from(env!("CARGO_BIN_EXE_goat2-parity-goat2-runner"));
    if !runner.with_file_name("goat2-host").is_file() {
        // A missing host must not turn these tests into silent passes (review on b62d034):
        // skipping needs an explicit opt-out.
        if std::env::var_os("GOAT2_PARITY_ALLOW_SKIP").is_some_and(|v| v == "1") {
            println!(
                "SKIPPED goat2 runner process test: no goat2-host (GOAT2_PARITY_ALLOW_SKIP=1)"
            );
            return false;
        }
        panic!(
            "goat2-host is not built next to the runner: run cargo build -p goat2-host --bins first (cargo test --workspace builds it), or set GOAT2_PARITY_ALLOW_SKIP=1 to skip"
        );
    }
    true
}

/// One runner process over a scenario, with extra environment for it.
fn run_with(scenario: &Path, env: &[(&str, &str)]) -> Option<ObservedTrace> {
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let runner = PathBuf::from(env!("CARGO_BIN_EXE_goat2-parity-goat2-runner"));
    if !host_built() {
        return None;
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

/// One run with the run folder kept (GOAT2_PARITY_KEEP_DIR): the trace and that folder.
fn run_kept(scenario: &Path) -> Option<(ObservedTrace, PathBuf)> {
    if !host_built() {
        return None;
    }
    let out = std::env::temp_dir().join(format!(
        "goat2-runner-kept-{}-{}.json",
        std::process::id(),
        scenario.file_name().unwrap().to_string_lossy()
    ));
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_goat2-parity-goat2-runner"))
        .env("GOAT2_PARITY_KEEP_DIR", "1")
        .arg("--scenario")
        .arg(scenario)
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let kept = stderr
        .lines()
        .find_map(|l| l.strip_prefix("kept "))
        .map(PathBuf::from)
        .expect("the runner names the kept folder");
    let trace = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    let _ = std::fs::remove_file(&out);
    Some((trace, kept))
}

/// The assistant items the host logged for the run's threads, as JSON text.
fn assistant_items(kept: &Path) -> Vec<String> {
    let mut items = Vec::new();
    for dir in std::fs::read_dir(kept.join("data/threads"))
        .unwrap()
        .flatten()
    {
        let Ok(log) = std::fs::read_to_string(dir.path().join("goat.jsonl")) else {
            continue;
        };
        for line in log.lines() {
            let line: serde_json::Value = serde_json::from_str(line).unwrap();
            if line["type"] == "item.completed"
                && line["item"]["id"]
                    .as_str()
                    .is_some_and(|id| id.contains(":assistant:"))
            {
                items.push(line["item"].to_string());
            }
        }
    }
    items
}

/// An fx turn through the real host and the ACP replay agent (Part 2 P2-D, ACP providers): the
/// thread runs on fx, GOAT's prompt carries the MCP bridge hint and no Grok search_tool sentence
/// (the recording's textContains/textExcludes), and the two streamed chunks become one answer.
#[test]
fn fx_simple_turn_passes_on_goat2() {
    let dir = scenarios().join("fx_simple_turn");
    let Some((trace, kept)) = run_kept(&dir) else {
        return;
    };
    let answers = assistant_items(&kept);
    let _ = std::fs::remove_dir_all(&kept);
    assert_eq!(trace.target, "goat2");
    assert_eq!(trace.outcome, Outcome::Ok, "{trace:?}");
    assert!(trace.streams["fx"].consumed_all, "{trace:?}");
    let report = compare(&LoadedScenario::load(&dir).unwrap(), &trace);
    assert!(report.passed(), "{report:?}");
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert!(
        answers[0].contains("fx parity ok (streamed)"),
        "{answers:?}"
    );
}

/// A Codex scenario needs no ACP replay agent (review r1): it runs with that program missing.
#[test]
fn a_codex_scenario_runs_without_the_acp_replay_agent() {
    let dir = scenarios().join("simple_turn");
    let missing = std::env::temp_dir().join("goat2-parity-no-such-fake-acp");
    let Some(trace) = run_with(
        &dir,
        &[("GOAT2_PARITY_FAKE_ACP_BIN", missing.to_str().unwrap())],
    ) else {
        return;
    };
    assert_eq!(trace.outcome, Outcome::Ok, "{trace:?}");
    let report = compare(&LoadedScenario::load(&dir).unwrap(), &trace);
    assert!(report.passed(), "{report:?}");
}

/// GOAT stops a streaming fx turn: session/cancel reaches the agent and the run ends interrupted.
#[test]
fn fx_interrupt_ack_then_terminal_passes_on_goat2() {
    let dir = scenarios().join("fx_interrupt_ack_then_terminal");
    let Some(trace) = run(&dir) else { return };
    assert_eq!(trace.outcome, Outcome::Ok, "{trace:?}");
    assert!(trace.streams["fx"].consumed_all, "{trace:?}");
    let report = compare(&LoadedScenario::load(&dir).unwrap(), &trace);
    assert!(report.passed(), "{report:?}");
}

/// fx answers the prompt with an error: the run fails with the agent's error and opens no request.
#[test]
fn fx_prompt_error_fails_run_passes_on_goat2() {
    let dir = scenarios().join("fx_prompt_error_fails_run");
    let Some(trace) = run(&dir) else { return };
    assert_eq!(trace.outcome, Outcome::Ok, "{trace:?}");
    assert!(trace.streams["fx"].consumed_all, "{trace:?}");
    let report = compare(&LoadedScenario::load(&dir).unwrap(), &trace);
    assert!(report.passed(), "{report:?}");
}

/// The prompt check bites: a recording that forbids the bridge hint GOAT does send fails the
/// stream, so the search_tool exclusion in fx_simple_turn is a real assertion.
#[test]
fn an_fx_prompt_breaking_the_text_check_fails_on_goat2() {
    let src = scenarios().join("fx_simple_turn");
    // A written session names its own folder, so the copy keeps the folder name.
    let root = std::env::temp_dir().join(format!("goat2-runner-fx-text-{}", std::process::id()));
    let dir = root.join("fx_simple_turn");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(dir.join("transcripts")).unwrap();
    let recording = std::fs::read_to_string(src.join("transcripts/fx.ndjson")).unwrap();
    assert!(recording.contains(r#""textExcludes":["search_tool"]"#));
    let edited = recording.replace(
        r#""textExcludes":["search_tool"]"#,
        r#""textExcludes":["acp-mcp-call"]"#,
    );
    std::fs::write(dir.join("transcripts/fx.ndjson"), &edited).unwrap();
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(src.join("scenario.json")).unwrap()).unwrap();
    let sha = goat2_parity::transcript::sha256(edited.as_bytes());
    json["streams"]["fx"]["provenance"]["sha256"] = sha.clone().into();
    json["streams"]["fx"]["provenance"]["sourceSha256"] = sha.into();
    std::fs::write(
        dir.join("scenario.json"),
        serde_json::to_vec(&json).unwrap(),
    )
    .unwrap();
    let trace = run(&dir);
    let loaded = LoadedScenario::load(&dir).unwrap();
    let _ = std::fs::remove_dir_all(&root);
    let Some(trace) = trace else { return };
    assert!(
        trace.streams["fx"]
            .outbound_mismatches
            .iter()
            .any(|m| m.contains(r#"carries "acp-mcp-call""#)),
        "{trace:?}"
    );
    assert!(!compare(&loaded, &trace).passed());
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
