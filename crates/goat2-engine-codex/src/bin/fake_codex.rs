//! `goat2-fake-codex`: replays a recorded `codex app-server` session.
//!
//! The transcript path comes from `GOAT2_FAKE_CODEX_TRANSCRIPT`; arguments (`app-server`, `-c ...`)
//! are ignored. Each `expect_outbound` reads one line from stdin and compares it structurally
//! (exit 3 on mismatch, 4 on EOF); each `emit_inbound` writes one line, after `afterMs` (capped at
//! 50 ms unless `GOAT2_FAKE_CODEX_REALTIME=1`); `runtime_exit` exits (0 success, 1 otherwise).
//! Recorded request ids are bound to the live ids GOAT used, and responses are rewritten to them.
//!
//! One request out of band: a session's account/rateLimits/read (sent once at open) that the
//! transcript does not expect at that point is answered with an account without limits, the answer
//! a Codex without rate limits gives, so recordings made before GOAT sent it still replay. A
//! transcript that records the read matches it like any other frame.
//! Likewise, an unrecorded first `thread/goal/get` after opening a thread gets method-not-found;
//! recordings that test startup reconciliation explicitly label that expectation.
//! And a session's route read (a `config/read` without `includeLayers`, sent once at open; it
//! decides whether the sign-in's own limits apply, src/engine.rs `read_usage`) that the
//! transcript does not expect at that point gets an empty config, Codex's own OpenAI service.
//! And a `thread/backgroundTerminals/list` (sent each time the session becomes quiet, SB-04) that
//! the transcript does not expect at that point gets an empty page.
//!
//! Test switches: `GOAT2_FAKE_CODEX_STDIN_LOG` appends every line read from stdin to that file
//! (what really reached the child); `GOAT2_FAKE_CODEX_HOLD_BEFORE_METHOD` with
//! `GOAT2_FAKE_CODEX_HOLD_PATH` and `GOAT2_FAKE_CODEX_HOLD_RELEASE_PATH` stops reading stdin when
//! the transcript first expects that method, writes the hold marker, and reads on once the release
//! marker exists (bounded at 30 s), so a large frame stays stuck in the pipe meanwhile.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::time::Duration;

use goat2_engine_codex::transcript::{Entry, ExitKind, MatchRules, Transcript, frames_match};
use serde_json::Value;

fn main() {
    if let Some(file) = std::env::var_os("GOAT2_FAKE_CODEX_STARTS")
        && std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)
            .and_then(|mut out| writeln!(out, "{}", std::process::id()))
            .is_err()
    {
        fail(2, "could not record start");
    }
    if let Some(expected) = std::env::var_os("GOAT2_FAKE_CODEX_EXPECT_HOME")
        && std::env::var_os("CODEX_HOME").as_ref() != Some(&expected)
    {
        fail(2, "wrong Codex home");
    }
    let path = match std::env::var("GOAT2_FAKE_CODEX_TRANSCRIPT") {
        Ok(path) => path,
        Err(_) => fail(2, "GOAT2_FAKE_CODEX_TRANSCRIPT is not set"),
    };
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| fail(2, &format!("read {path}: {e}")));
    let transcript: Transcript =
        serde_json::from_str(&text).unwrap_or_else(|e| fail(2, &format!("parse {path}: {e}")));
    let realtime = std::env::var("GOAT2_FAKE_CODEX_REALTIME").is_ok_and(|v| v == "1");
    let rules = MatchRules::for_transcript(&transcript);
    let stdin = std::io::stdin();
    let mut raw_lines = stdin.lock().lines();
    let stdin_log = std::env::var_os("GOAT2_FAKE_CODEX_STDIN_LOG");
    let mut lines = std::iter::from_fn(move || {
        let line = raw_lines.next()?;
        if let (Some(path), Ok(text)) = (&stdin_log, &line) {
            let logged = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut file| writeln!(file, "{text}"));
            if let Err(e) = logged {
                fail(2, &format!("write stdin log: {e}"));
            }
        }
        Some(line)
    });
    let mut hold = std::env::var("GOAT2_FAKE_CODEX_HOLD_BEFORE_METHOD").ok();
    let mut stdout = std::io::stdout().lock();
    let mut ids: HashMap<String, Value> = HashMap::new();
    let mut pending: Vec<Value> = Vec::new();
    let mut opened = false;
    let mut startup_goal_read_seen = false;

    for (index, entry) in transcript.entries.iter().enumerate() {
        match entry {
            Entry::ExpectOutbound {
                frame,
                wildcards,
                label,
            } => {
                let expected_rules = rules.with_extra_wildcards(wildcards);
                if hold.is_some()
                    && frame.get("method").and_then(Value::as_str) == hold.as_deref()
                    && pending.is_empty()
                {
                    hold = None;
                    hold_reading();
                }
                let actual = loop {
                    if let Some(position) = pending
                        .iter()
                        .position(|actual| frames_match(frame, actual, &expected_rules).is_ok())
                    {
                        break pending.remove(position);
                    }
                    let line = match lines.next() {
                        Some(Ok(line)) => line,
                        _ => fail(
                            4,
                            &format!(
                                "entry {index}: stdin closed while expecting {}",
                                describe(frame, label)
                            ),
                        ),
                    };
                    let actual: Value = serde_json::from_str(&line).unwrap_or_else(|e| {
                        fail(
                            3,
                            &format!("entry {index}: outbound line is not JSON: {e}: {line}"),
                        )
                    });
                    if opened
                        && !startup_goal_read_seen
                        && actual.get("method").and_then(Value::as_str) == Some("thread/goal/get")
                    {
                        startup_goal_read_seen = true;
                        if label.as_deref() != Some("startup-goal-read") {
                            answer_unsupported_goal_read(&actual, &mut stdout);
                            continue;
                        }
                    }
                    if is_route_read(&actual)
                        && frames_match(frame, &actual, &expected_rules).is_err()
                    {
                        answer_route_read(&actual, &mut stdout);
                        continue;
                    }
                    if is_terminals_list(&actual)
                        && frames_match(frame, &actual, &expected_rules).is_err()
                    {
                        answer_no_terminals(&actual, &mut stdout);
                        continue;
                    }
                    if frames_match(frame, &actual, &expected_rules).is_ok() {
                        break actual;
                    }
                    // These two independent reads are issued concurrently by the probe. Hold
                    // an early request only when the recording explicitly expects that request
                    // later; every other transcript ordering remains strict.
                    let expected_method = frame.get("method").and_then(Value::as_str);
                    let actual_method = actual.get("method").and_then(Value::as_str);
                    let concurrent_pair = matches!(
                        (expected_method, actual_method),
                        (Some("model/list"), Some(USAGE_READ))
                            | (Some(USAGE_READ), Some("model/list"))
                    );
                    let concurrent_pair = concurrent_pair
                        || matches!(
                            (expected_method, actual_method),
                            (
                                Some("config/read" | "model/list" | USAGE_READ),
                                Some("skills/list")
                            ) | (
                                Some("skills/list"),
                                Some("config/read" | "model/list" | USAGE_READ)
                            )
                        );
                    let recorded_later = transcript.entries[index + 1..]
                        .iter()
                        .take_while(|entry| !matches!(entry, Entry::RuntimeExit { .. }))
                        .any(|entry| match entry {
                            Entry::ExpectOutbound {
                                frame, wildcards, ..
                            } => {
                                frames_match(frame, &actual, &rules.with_extra_wildcards(wildcards))
                                    .is_ok()
                            }
                            _ => false,
                        });
                    if concurrent_pair && recorded_later {
                        pending.push(actual);
                        continue;
                    }
                    if expected_method != Some(USAGE_READ) && answer_usage_read(&line, &mut stdout)
                    {
                        continue;
                    }
                    if expected_method != Some("skills/list")
                        && !recorded_later
                        && answer_skills_read(&line, &mut stdout)
                    {
                        continue;
                    }
                    let mismatch = frames_match(frame, &actual, &expected_rules).unwrap_err();
                    fail(
                        3,
                        &format!(
                            "entry {index}: {mismatch}\nexpected: {frame}\nactual:   {actual}"
                        ),
                    );
                };
                if matches!(
                    actual.get("method").and_then(Value::as_str),
                    Some("thread/start" | "thread/resume")
                ) {
                    opened = true;
                }
                // Optional test handshake: publish only after this request was received and checked.
                if let (Ok(method), Some(path)) = (
                    std::env::var("GOAT2_FAKE_CODEX_READY_METHOD"),
                    std::env::var_os("GOAT2_FAKE_CODEX_READY_PATH"),
                ) && frame.get("method").and_then(Value::as_str) == Some(method.as_str())
                {
                    std::fs::write(path, b"ready\n")
                        .unwrap_or_else(|e| fail(2, &format!("write ready marker: {e}")));
                    if let Some(release) = std::env::var_os("GOAT2_FAKE_CODEX_RELEASE_PATH") {
                        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
                        while !std::path::Path::new(&release).exists() {
                            if std::time::Instant::now() >= until {
                                fail(2, "release marker timed out");
                            }
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                    }
                }
                if frame.get("method").is_some()
                    && let (Some(recorded), Some(live)) = (frame.get("id"), actual.get("id"))
                {
                    let key = recorded.to_string();
                    if ids.contains_key(&key) {
                        fail(3, &format!("entry {index}: recorded id {key} bound twice"));
                    }
                    ids.insert(key, live.clone());
                }
            }
            Entry::EmitInbound {
                frame, after_ms, ..
            } => {
                if let Some(ms) = after_ms {
                    let ms = if realtime { *ms } else { (*ms).min(50) };
                    if ms > 0 {
                        std::thread::sleep(Duration::from_millis(ms));
                    }
                }
                let mut frame = frame.clone();
                let is_response = frame.get("method").is_none();
                if is_response
                    && let Some(id) = frame.get("id").map(Value::to_string)
                    && let Some(live) = ids.get(&id)
                {
                    frame["id"] = live.clone();
                }
                if writeln!(stdout, "{frame}")
                    .and_then(|_| stdout.flush())
                    .is_err()
                {
                    fail(5, &format!("entry {index}: stdout closed"));
                }
            }
            Entry::RuntimeExit { status, .. } => {
                if !pending.is_empty() {
                    fail(3, "buffered outbound frames remained at runtime exit");
                }
                std::process::exit(if *status == ExitKind::Success { 0 } else { 1 });
            }
        }
    }
    if !pending.is_empty() {
        fail(
            3,
            "buffered outbound frames remained after the transcript ended",
        );
    }
    // Done: wait for GOAT to close stdin.
    for line in lines {
        match line {
            Ok(line) if line.trim().is_empty() => {}
            Ok(line) if answer_usage_read(&line, &mut stdout) => {}
            Ok(line) if answer_skills_read(&line, &mut stdout) => {}
            Ok(line)
                if serde_json::from_str::<Value>(&line)
                    .ok()
                    .is_some_and(|frame| {
                        is_route_read(&frame) && {
                            answer_route_read(&frame, &mut stdout);
                            true
                        }
                    }) => {}
            Ok(line)
                if serde_json::from_str::<Value>(&line)
                    .ok()
                    .is_some_and(|frame| {
                        is_terminals_list(&frame) && {
                            answer_no_terminals(&frame, &mut stdout);
                            true
                        }
                    }) => {}
            Ok(line)
                if opened
                    && !startup_goal_read_seen
                    && serde_json::from_str::<Value>(&line)
                        .ok()
                        .is_some_and(|frame| {
                            if frame.get("method").and_then(Value::as_str)
                                == Some("thread/goal/get")
                            {
                                startup_goal_read_seen = true;
                                answer_unsupported_goal_read(&frame, &mut stdout);
                                true
                            } else {
                                false
                            }
                        }) => {}
            Ok(line) => fail(
                3,
                &format!("unexpected outbound frame after the transcript ended: {line}"),
            ),
            Err(_) => break,
        }
    }
}

const USAGE_READ: &str = "account/rateLimits/read";

/// SB-04: the driver asks for background terminals each time it becomes quiet. A transcript that
/// does not expect the list at that point gets an empty page (a recording without terminals); one
/// that records it matches it like any other frame.
fn is_terminals_list(frame: &Value) -> bool {
    frame.get("method").and_then(Value::as_str) == Some("thread/backgroundTerminals/list")
}

fn answer_no_terminals(frame: &Value, stdout: &mut impl Write) {
    let Some(id) = frame.get("id") else {
        fail(3, "background terminal list has no id")
    };
    let answer = serde_json::json!({"id": id, "result": {"data": [], "nextCursor": null}});
    if writeln!(stdout, "{answer}")
        .and_then(|_| stdout.flush())
        .is_err()
    {
        fail(5, "stdout closed");
    }
}

fn answer_skills_read(line: &str, stdout: &mut impl Write) -> bool {
    let Ok(frame) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    if frame.get("method").and_then(Value::as_str) != Some("skills/list") {
        return false;
    }
    let (Some(id), Some(cwds)) = (
        frame.get("id"),
        frame.pointer("/params/cwds").and_then(Value::as_array),
    ) else {
        return false;
    };
    let data: Vec<Value> = cwds
        .iter()
        .filter_map(Value::as_str)
        .map(|cwd| serde_json::json!({"cwd":cwd,"skills":[]}))
        .collect();
    let answer = serde_json::json!({"id": id, "result": {"data":data}});
    if writeln!(stdout, "{answer}")
        .and_then(|_| stdout.flush())
        .is_err()
    {
        fail(5, "stdout closed");
    }
    true
}

fn answer_unsupported_goal_read(frame: &Value, stdout: &mut impl Write) {
    let Some(id) = frame.get("id") else {
        fail(3, "startup goal read has no id")
    };
    let answer =
        serde_json::json!({"id": id, "error": {"code": -32601, "message": "Method not found"}});
    if writeln!(stdout, "{answer}")
        .and_then(|_| stdout.flush())
        .is_err()
    {
        fail(5, "stdout closed");
    }
}

/// A session's route read: `config/read` without `includeLayers` (every other GOAT read sends it).
fn is_route_read(frame: &Value) -> bool {
    frame.get("method").and_then(Value::as_str) == Some("config/read")
        && frame.pointer("/params/includeLayers").is_none()
}

/// A session's unrecorded route read: an empty config, Codex's own OpenAI service.
fn answer_route_read(frame: &Value, stdout: &mut impl Write) {
    let Some(id) = frame.get("id") else {
        fail(3, "session route read has no id")
    };
    let answer = serde_json::json!({"id": id, "result": {"config": {}, "origins": {}}});
    if writeln!(stdout, "{answer}")
        .and_then(|_| stdout.flush())
        .is_err()
    {
        fail(5, "stdout closed");
    }
}

/// `GOAT2_FAKE_CODEX_HOLD_BEFORE_METHOD`: publish the hold marker, then wait for the release one.
fn hold_reading() {
    let (Some(marker), Some(release)) = (
        std::env::var_os("GOAT2_FAKE_CODEX_HOLD_PATH"),
        std::env::var_os("GOAT2_FAKE_CODEX_HOLD_RELEASE_PATH"),
    ) else {
        fail(
            2,
            "a hold needs GOAT2_FAKE_CODEX_HOLD_PATH and _RELEASE_PATH",
        );
    };
    std::fs::write(&marker, b"holding\n")
        .unwrap_or_else(|e| fail(2, &format!("write hold marker: {e}")));
    let until = std::time::Instant::now() + Duration::from_secs(30);
    while !std::path::Path::new(&release).exists() {
        if std::time::Instant::now() >= until {
            fail(2, "hold release marker timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Answers `line` when it is an account/rateLimits/read the transcript does not expect here.
fn answer_usage_read(line: &str, stdout: &mut impl Write) -> bool {
    let Ok(frame) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    if frame.get("method").and_then(Value::as_str) != Some(USAGE_READ) {
        return false;
    }
    let Some(id) = frame.get("id") else {
        return false;
    };
    let answer = serde_json::json!({"id": id, "result": {"rateLimits": {
        "limitId": null, "limitName": null, "primary": null, "secondary": null}}});
    if writeln!(stdout, "{answer}")
        .and_then(|_| stdout.flush())
        .is_err()
    {
        fail(5, "stdout closed");
    }
    true
}

fn describe(frame: &Value, label: &Option<String>) -> String {
    label
        .clone()
        .or_else(|| {
            frame
                .get("method")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| frame.to_string())
}

fn fail(code: i32, message: &str) -> ! {
    eprintln!("goat2-fake-codex: {message}");
    std::process::exit(code);
}
