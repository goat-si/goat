//! Deterministic MSP test host. GOAT2_FAKE_MUSE_SCENARIO points at a JSON object:
//! `schema` overrides the initialize schema; `withholdSessionMcp` removes that grant;
//! `models` is the model/list result; `ignoreEof` keeps the process alive after EOF;
//! `overloaded` maps method names to a number of initial overloaded replies; `delayMs` maps method
//! names to a pause in milliseconds before their answer; `results` maps method names to the result that
//! replaces the default one, or to an array with one result per call (the last repeats); `errors` maps
//! method names to the `data.kind` every call is refused with; `refuse` maps method names to the first call
//! refused with `commandRejected`; `ignoreTerm` ignores SIGTERM. `before` is `after` for plain
//! notifications sent ahead of the answer.
//! `after` maps method names to arrays of arrays of frames, one array per occurrence;
//! frames are JSON-RPC objects, or `{ "method": ..., "params": ... }` notifications.
//! `{ "garbage": "..." }` emits a literal line; `{ "exit": true }` exits immediately. `{ "serverRequest": "method",
//! "params": ... }` emits a request with an incrementing positive integer id.
//! `$sessionId` and `$turnId` string values in scripted frames are substituted with
//! the current session and most recent turn IDs. GOAT2_FAKE_MUSE_LOG records every
//! incoming frame, including responses to server requests, as newline-delimited JSON.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::time::Duration;

const FINGERPRINT: &str = "sha256:eae467ab60cb9a5d5af4de616830f065e59375c987fd59269c8cc33ed2a1137f";

fn emit(value: &Value) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}
fn substitute(value: &mut Value, session: &str, turn: &str) {
    match value {
        Value::String(s) if s == "$sessionId" => *s = session.to_string(),
        Value::String(s) if s == "$turnId" => *s = turn.to_string(),
        Value::Array(a) => a.iter_mut().for_each(|v| substitute(v, session, turn)),
        Value::Object(o) => o.values_mut().for_each(|v| substitute(v, session, turn)),
        _ => {}
    }
}
/// `muse skills ...`: `skills` is the printed answer, after `skillsDelayMs`, and `skillsFailure` exits 1.
/// The run is logged as a `cli/skills` frame with its arguments and folder.
fn list_skills(scenario: &Value, args: &[String]) {
    let cwd = std::env::current_dir().unwrap_or_default();
    let log = std::env::var_os("GOAT2_FAKE_MUSE_LOG").and_then(|path| {
        (std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path))
        .ok()
    });
    if let Some(mut log) = log {
        let run = json!({ "method": "cli/skills", "params": { "args": args, "cwd": cwd } });
        let _ = writeln!(log, "{run}");
    }
    if scenario["skillsFailure"] == true {
        std::process::exit(1);
    }
    std::thread::sleep(Duration::from_millis(
        scenario["skillsDelayMs"].as_u64().unwrap_or(0),
    ));
    println!(
        "{}",
        scenario
            .get("skills")
            .unwrap_or(&json!({ "skills": [], "diagnostics": [] }))
    );
}

fn main() {
    let scenario: Value = std::env::var_os("GOAT2_FAKE_MUSE_SCENARIO")
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_else(|| json!({}));
    #[cfg(unix)]
    if scenario.get("ignoreTerm").and_then(Value::as_bool) == Some(true) {
        // SAFETY: sets this process's own disposition before any thread starts.
        unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
    }
    if std::env::args().any(|arg| arg == "--version") {
        if scenario.get("versionFailure").and_then(Value::as_bool) == Some(true) {
            std::process::exit(1);
        }
        println!("muse 1.4.6");
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "skills") {
        return list_skills(&scenario, &args);
    }
    let mut log = std::env::var_os("GOAT2_FAKE_MUSE_LOG").and_then(|p| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .ok()
    });
    let mut initialized = false;
    let mut counts: HashMap<String, u64> = HashMap::new();
    let mut turn = String::new();
    let mut session = String::from("fake-session");
    let mut request_id = 1u64;
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(frame) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(log) = &mut log {
            let _ = writeln!(log, "{frame}");
            let _ = log.flush();
        }
        let Some(method) = frame.get("method").and_then(Value::as_str) else {
            continue;
        };
        let count = counts.entry(method.to_string()).or_default();
        let occurrence = *count;
        *count += 1;
        let params = frame.get("params").cloned().unwrap_or_else(|| json!({}));
        if method == "initialized" {
            initialized = true;
        }
        if let Some(id) = frame.get("id") {
            if scenario["ambiguousSize"] == method {
                emit(
                    &json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"upstream HTTP 413","data":{"kind":"internalError","status":413}}}),
                );
                continue;
            }
            if method == "turn/start"
                && occurrence >= scenario["rejectFrom"].as_u64().unwrap_or(0)
                && occurrence < scenario["rejectLarge"].as_u64().unwrap_or(0)
            {
                emit(
                    &json!({"jsonrpc":"2.0","id":id,"error":{"code":413,"message":"HTTP 413 Payload Too Large","data":{"kind":"inputTooLarge"}}}),
                );
                continue;
            }
            if method == "turn/start"
                && let Some(max) = scenario["maxBytes"].as_u64()
                && params.to_string().len() as u64 > max
            {
                emit(
                    &json!({"jsonrpc":"2.0","id":id,"error":{"code":413,"message":format!("The request exceeds the maximum of {max} bytes"),"data":{"kind":"inputTooLarge"}}}),
                );
                continue;
            }
            let overloaded = scenario
                .get("overloaded")
                .and_then(|v| v.get(method))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let error = if method != "initialize" && !initialized {
                Some(("notInitialized", -32002))
            } else if occurrence < overloaded {
                Some(("overloaded", -32001))
            } else if let Some(kind) = scenario
                .get("errors")
                .and_then(|v| v.get(method))
                .and_then(Value::as_str)
            {
                Some((kind, -32000))
            } else if scenario
                .get("refuse")
                .and_then(|v| v.get(method))
                .and_then(Value::as_u64)
                .is_some_and(|first| occurrence >= first)
            {
                Some(("commandRejected", -32030))
            } else {
                None
            };
            let early = scenario
                .get("before")
                .and_then(|v| v.get(method))
                .and_then(|v| v.get(occurrence as usize))
                .and_then(Value::as_array);
            for frame in early.into_iter().flatten() {
                let mut frame = frame.clone();
                substitute(&mut frame, &session, &turn);
                frame["jsonrpc"] = json!("2.0");
                emit(&frame);
            }
            if let Some((kind, code)) = error {
                emit(
                    &json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":kind,"data":{"kind":kind,"retryable":kind == "overloaded"}}}),
                );
                continue;
            }
            let result = match method {
                "initialize" => {
                    let requested = params
                        .pointer("/capabilities/requestedCapabilities")
                        .cloned()
                        .unwrap_or_else(|| json!([]));
                    let granted = if scenario.get("withholdSessionMcp").and_then(Value::as_bool)
                        == Some(true)
                    {
                        json!([])
                    } else {
                        requested
                    };
                    json!({"schema":scenario.get("schema").cloned().unwrap_or_else(|| json!({"version":1,"fingerprint":FINGERPRINT})),"grantedCapabilities":granted,"serverInfo":{"name":"muse","version":"1.4.6"}})
                }
                "session/start" | "session/resume" => {
                    if let Some(id) = params.get("sessionId").and_then(Value::as_str) {
                        session = id.to_string();
                    }
                    let history = scenario
                        .get("history")
                        .cloned()
                        .unwrap_or_else(|| json!({"mode":"none","noneReason":"excluded"}));
                    json!({"session":{"sessionId":session},"history":history})
                }
                "turn/steer" => {
                    json!({"commandId":params.get("commandId"),"turnId":params.get("expectedTurnId")})
                }
                "model/list" => scenario
                    .get("models")
                    .cloned()
                    .unwrap_or_else(|| json!({"models":[]})),
                "turn/start" => {
                    turn = params
                        .get("commandId")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    json!({"commandId":turn,"turnId":turn,"disposition":"started"})
                }
                _ => json!({"commandId":params.get("commandId")}),
            };
            let scripted = scenario.get("results").and_then(|v| v.get(method));
            let result = match scripted {
                Some(Value::Array(each)) => each.get(occurrence as usize).or(each.last()),
                other => other,
            }
            .cloned()
            .map(|mut scripted| {
                substitute(&mut scripted, &session, &turn);
                scripted
            })
            .unwrap_or(result);
            // `delayMs` maps a method to a pause before its answer (a slow admission).
            if let Some(ms) = scenario
                .get("delayMs")
                .and_then(|v| v.get(method))
                .and_then(Value::as_u64)
            {
                std::thread::sleep(Duration::from_millis(ms));
            }
            emit(&json!({"jsonrpc":"2.0","id":id,"result":result}));
        }
        if method == "turn/interrupt" {
            emit(
                &json!({"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":session,"turnId":params.get("turnId").and_then(Value::as_str).unwrap_or(&turn),"terminal":"cancelled"},"emittedAtMs":0}),
            );
        }
        if let Some(frames) = scenario
            .get("after")
            .and_then(|v| v.get(method))
            .and_then(Value::as_array)
            .and_then(|v| v.get(occurrence as usize))
            .and_then(Value::as_array)
        {
            for frame in frames {
                let mut frame = frame.clone();
                substitute(&mut frame, &session, &turn);
                if frame.get("exit").and_then(Value::as_bool) == Some(true) {
                    std::process::exit(0);
                }
                if let Some(line) = frame.get("garbage").and_then(Value::as_str) {
                    println!("{line}");
                    continue;
                }
                if let Some(name) = frame.get("serverRequest").and_then(Value::as_str) {
                    emit(
                        &json!({"jsonrpc":"2.0","id":request_id,"method":name,"params":frame.get("params").cloned().unwrap_or_else(|| json!({}))}),
                    );
                    request_id += 1;
                } else {
                    if let Some(object) = frame.as_object_mut() {
                        object.entry("jsonrpc").or_insert(json!("2.0"));
                        if !object.contains_key("id") {
                            object.entry("emittedAtMs").or_insert(json!(0));
                        }
                    }
                    emit(&frame);
                    let receipt = match frame.get("method").and_then(Value::as_str) {
                        Some("approval/requested") => Some("approval/request"),
                        Some("userInput/requested") => Some("userInput/request"),
                        _ => None,
                    };
                    if let Some(method) = receipt {
                        emit(
                            &json!({"jsonrpc":"2.0","id":request_id,"method":method,"params":frame.get("params").cloned().unwrap_or_else(|| json!({}))}),
                        );
                        request_id += 1;
                    }
                }
            }
        }
    }
    if scenario.get("ignoreEof").and_then(Value::as_bool) == Some(true) {
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }
}
