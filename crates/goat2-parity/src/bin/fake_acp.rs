//! The ACP agent the GOAT 2 runner hands the host as fx (GOAT2_FX_BIN): it replays one recorded
//! ACP session per process (goat2_parity::fake_acp) and answers the host's provider probes
//! itself, so no real agent, account or model call is ever involved.
//!
//! Environment (set by the runner on the host, which passes it on): GOAT2_PARITY_ACP_TRANSCRIPT
//! (the materialized recording), GOAT2_PARITY_ACP_DIR (claims, reports, side-call log) and
//! GOAT2_PARITY_FAKE_DIR + GOAT2_PARITY_FAKE_HOLD (the turn-end budget shared with the fake codex).
use goat2_parity::{
    fake_acp::{Out, Replay},
    fake_codex::take_completion,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::mpsc,
    time::Duration,
};

/// The version every probe reads.
const VERSION: &str = "0.0.0-goat2-parity";
/// The model the probes list and report as the default.
const MODEL: &str = "parity-replay";

/// Append one line to the side-call log (probes and any launch this fake does not serve).
fn log_side(args: &[String], kind: &str) {
    let Some(dir) = std::env::var_os("GOAT2_PARITY_ACP_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("side-calls.jsonl"))
    {
        let _ = writeln!(file, "{}", json!({"kind": kind, "args": args}));
    }
}

/// Every frame GOAT sent this process, one JSON line each in `frames-<claim>.jsonl`: what a
/// person writing or fixing a recording reads (the run folder stays with GOAT2_PARITY_KEEP_DIR).
fn log_frame(dir: &std::path::Path, claim: usize, message: &Value) {
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(format!("frames-{claim}.jsonl")))
    {
        let _ = writeln!(
            file,
            "{}",
            goat2_parity::fake_acp::redact(&message.to_string())
        );
    }
}

/// A provider probe the host runs at start: answered here, never from the recording.
/// Some(exit code) when answered.
fn probe(args: &[String]) -> Option<i32> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if std::env::var("GOAT2_PARITY_ACP_FLAVOR").as_deref() == Ok("cursor") {
        // goat2-engine-cursor probe.rs: `--version`, `status` and `--list-models` text.
        let answer = match words.as_slice() {
            ["--version"] => VERSION.to_owned(),
            ["status"] => "Logged in as parity-replay".to_owned(),
            ["--list-models"] => format!("{MODEL} - Parity replay (default)"),
            _ => return None,
        };
        log_side(args, "probe");
        println!("{answer}");
        return Some(0);
    }
    let answer = match words.as_slice() {
        ["--version"] | ["version"] => format!("fx {VERSION}"),
        // fx 0.0.13 status.ts: signed in, the default model, its modes (full access offered).
        ["status", "--json"] => json!({
            "auth": "parity-replay",
            "model": MODEL,
            "modes": [{"id": "ask"}, {"id": "auto"}, {"id": "full-access"}],
        })
        .to_string(),
        ["models", "--json"] => json!({"ids": [MODEL]}).to_string(),
        _ => return None,
    };
    log_side(args, "probe");
    println!("{answer}");
    Some(0)
}

/// The launch arguments of the flavor this process stands in for (`GOAT2_PARITY_ACP_FLAVOR`,
/// set by the runner; fx when absent). fx launches `fx acp` (goat2-engine-acp agents/fx.rs
/// `launch`). Antigravity with a harness binary passes `--alsologtostderr` (Linux adds
/// `--uid=` first), and without one `acp --gemini-dir <dir> --app-data-dir antigravity-acp`
/// (agents/antigravity_auth.rs `spawn_args`).
fn serves_acp(args: &[String]) -> bool {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match std::env::var("GOAT2_PARITY_ACP_FLAVOR").as_deref() {
        Ok("antigravity") => matches!(
            words.as_slice(),
            ["--alsologtostderr"]
                | ["--uid=", "--alsologtostderr"]
                | [
                    "acp",
                    "--gemini-dir",
                    _,
                    "--app-data-dir",
                    "antigravity-acp"
                ]
        ),
        // Grok: `[--permission-mode <mode>] agent [--always-approve] stdio` (agents/grok.rs:88).
        Ok("grok") => matches!(
            words.as_slice(),
            ["agent", "--always-approve", "stdio"]
                | ["--permission-mode", "auto" | "default", "agent", "stdio"]
        ),
        // Cursor: `cursor-agent --disable-auto-update [--trust] acp`, with `--trust` only under Full
        // Access (goat2-engine-cursor args.rs `acp_args`).
        Ok("cursor") => matches!(
            words.as_slice(),
            ["--disable-auto-update", "acp"] | ["--disable-auto-update", "--trust", "acp"]
        ),
        _ => words == ["acp"],
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = probe(&args) {
        std::process::exit(code);
    }
    if !serves_acp(&args) {
        log_side(&args, "refused");
        eprintln!("goat2-parity-fake-acp: unsupported arguments {args:?}");
        std::process::exit(2);
    }
    let var = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| format!("missing {name}"))
    };
    let transcript = var("GOAT2_PARITY_ACP_TRANSCRIPT")?;
    let dir = var("GOAT2_PARITY_ACP_DIR")?;
    let hold_dir = var("GOAT2_PARITY_FAKE_DIR")?;
    let hold = std::env::var_os("GOAT2_PARITY_FAKE_HOLD").is_some_and(|v| v == "1");
    let mut replay = Replay::open(&transcript, &dir)?;
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut stdout = io::stdout().lock();
    let mut pending: VecDeque<Out> = replay.flush().into();
    loop {
        // Write what the hold allows, in recorded order.
        while let Some(front) = pending.front() {
            let message = match front {
                Out::Send(message) => message,
                Out::HoldTurnEnd(message) => {
                    if !take_completion(&hold_dir, hold)? {
                        break;
                    }
                    message
                }
            };
            serde_json::to_writer(&mut stdout, message)?;
            writeln!(stdout)?;
            pending.pop_front();
            replay.delivered();
        }
        stdout.flush()?;
        replay.write_report()?;
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) if line.trim().is_empty() => {}
            Ok(line) => match serde_json::from_str::<Value>(&line) {
                Ok(message) => {
                    log_frame(&dir, replay.claim(), &message);
                    pending.extend(replay.handle(&message))
                }
                Err(e) => {
                    replay
                        .report
                        .mismatches
                        .push(format!("GOAT sent a line that is not JSON: {e}"));
                }
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    replay.closed();
    replay.undelivered(pending.len());
    replay.write_report()?;
    Ok(())
}
