//! The Claude Code CLI the GOAT 2 runner hands the host (GOAT2_CLAUDE_BIN): it replays one
//! recorded stream-json session per process (goat2_parity::fake_claude) and answers the host's
//! provider probes itself (`--version`, `auth status`, the control probe), so no real CLI,
//! account or model call is ever involved.
//!
//! Environment (set by the runner on the host, which passes it on): GOAT2_PARITY_ACP_TRANSCRIPT
//! (the materialized recording), GOAT2_PARITY_ACP_DIR (claims, reports, frame and side-call
//! logs) and GOAT2_PARITY_FAKE_DIR + GOAT2_PARITY_FAKE_HOLD (the turn-end budget shared with the
//! fake codex).
use goat2_parity::{fake_acp::Out, fake_claude::Replay, fake_codex::take_completion};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::mpsc,
    time::Duration,
};

/// The CLI version the probes read (a release the driver fully supports).
const VERSION: &str = "2.1.332 (Claude Code)";

fn log_line(name: &str, line: &Value) {
    let Some(dir) = std::env::var_os("GOAT2_PARITY_ACP_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(name))
    {
        let _ = writeln!(
            file,
            "{}",
            goat2_parity::fake_acp::redact(&line.to_string())
        );
    }
}

/// `--version` and `auth status` (goat2-engine-claude probe.rs): Some(exit code) when answered.
fn probe(args: &[String]) -> Option<i32> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let answer = match words.as_slice() {
        ["--version"] => VERSION.to_owned(),
        ["auth", "status"] => json!({
            "loggedIn": true,
            "authMethod": "claude.ai",
            "apiProvider": "firstParty",
            "subscriptionType": "max",
        })
        .to_string(),
        _ => return None,
    };
    log_line("side-calls.jsonl", &json!({"kind": "probe", "args": args}));
    println!("{answer}");
    Some(0)
}

/// The control probe (probe.rs `probe_args`: an isolated stream-json run without session
/// persistence): every control request succeeds with an empty answer until GOAT closes stdin.
fn control_probe(args: &[String]) -> io::Result<()> {
    log_line(
        "side-calls.jsonl",
        &json!({"kind": "control-probe", "args": args}),
    );
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        let Ok(frame) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if frame["type"] != "control_request" {
            continue;
        }
        let answer = json!({"type": "control_response", "response": {"subtype": "success", "request_id": frame["request_id"], "response": {}}});
        writeln!(stdout, "{answer}")?;
        stdout.flush()?;
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = probe(&args) {
        std::process::exit(code);
    }
    let stream_json = args
        .windows(2)
        .any(|w| w[0] == "--input-format" && w[1] == "stream-json");
    if stream_json && args.iter().any(|a| a == "--no-session-persistence") {
        control_probe(&args)?;
        return Ok(());
    }
    if !stream_json {
        log_line(
            "side-calls.jsonl",
            &json!({"kind": "refused", "args": args}),
        );
        eprintln!("goat2-parity-fake-claude: unsupported arguments");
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
    log_line(
        "side-calls.jsonl",
        &json!({"kind": "session", "claim": replay.claim(), "args": args}),
    );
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
    let frames = format!("frames-{}.jsonl", replay.claim());
    loop {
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
                    log_line(&frames, &message);
                    pending.extend(replay.handle(&message));
                    // Written before the answer: GOAT may stop Claude as soon as it reads it.
                    replay.write_report()?;
                }
                Err(e) => replay
                    .report
                    .mismatches
                    .push(format!("GOAT sent a line that is not JSON: {e}")),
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
