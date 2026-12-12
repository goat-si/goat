//! The Pi CLI the GOAT 2 runner configures as the `pi` instance's binary (provider instance
//! `binaryPath`): it replays one recorded `--mode rpc` session per process
//! (goat2_parity::fake_claude with the Pi dialect) and answers the host's probes itself
//! (`--version` and the `--no-session --offline` discovery process), so no real CLI, account or
//! model call is ever involved.
//!
//! Environment as goat2-parity-fake-claude: GOAT2_PARITY_ACP_TRANSCRIPT, GOAT2_PARITY_ACP_DIR,
//! GOAT2_PARITY_FAKE_DIR and GOAT2_PARITY_FAKE_HOLD.
use goat2_parity::{fake_acp::Out, fake_claude::Replay, fake_codex::take_completion};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::mpsc,
    time::Duration,
};

/// The model the discovery process lists and reports as current (the slug is `parity/replay`).
const PROVIDER: &str = "parity";
const MODEL: &str = "replay";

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

/// The discovery process (goat2-engine-sdk pi/probe.rs `discovery_launch`): `get_state`,
/// `get_available_models` and `get_commands` answered until GOAT closes stdin.
fn discovery(args: &[String]) -> io::Result<()> {
    log_line(
        "side-calls.jsonl",
        &json!({"kind": "discovery", "args": args}),
    );
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(command) = serde_json::from_str::<Value>(&line?) else {
            continue;
        };
        let data = match command["type"].as_str() {
            Some("get_state") => {
                json!({"model": {"provider": PROVIDER, "id": MODEL}, "thinkingLevel": "off"})
            }
            Some("get_available_models") => {
                json!({"models": [{"provider": PROVIDER, "id": MODEL, "name": "Parity replay"}]})
            }
            Some("get_commands") => json!({"commands": []}),
            _ => Value::Null,
        };
        let answer = json!({"id": command["id"], "type": "response", "command": command["type"], "success": true, "data": data});
        writeln!(stdout, "{answer}")?;
        stdout.flush()?;
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["--version"] {
        log_line("side-calls.jsonl", &json!({"kind": "probe", "args": args}));
        println!("0.0.0-goat2-parity");
        return Ok(());
    }
    let rpc = args.windows(2).any(|w| w[0] == "--mode" && w[1] == "rpc");
    if rpc && args.iter().any(|a| a == "--offline") {
        discovery(&args)?;
        return Ok(());
    }
    if !rpc {
        log_line(
            "side-calls.jsonl",
            &json!({"kind": "refused", "args": args}),
        );
        eprintln!("goat2-parity-fake-pi: unsupported arguments");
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
