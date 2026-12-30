use std::io::Write;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Agent, append_line};

/// Play `GOAT_ACP_SCRIPT`. Returns false when a step answered the prompt.
pub(crate) fn play_script(
    agent: &Arc<Agent>,
    id: &Value,
    session: &str,
    path: &str,
    cancel_rx: &Receiver<()>,
) -> bool {
    let script = std::fs::read_to_string(path).unwrap_or_default();
    // `requestAsync` steps run on their own thread so later steps go on while the client holds
    // the request open; `join` waits for them (P2-B approval identity tests).
    let mut pending_requests = Vec::new();
    let mut answered = false;
    for line in script.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(step) = serde_json::from_str::<Value>(&line.replace("$SESSION", session)) else {
            continue;
        };
        if let Some(response) = step.get("respond") {
            agent.respond(id, response.clone());
            answered = true;
        } else if let Some(update) = step.get("update") {
            let target = step
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or(session);
            agent.update(target, update.clone());
        } else if let Some(method) = step.get("notify").and_then(Value::as_str) {
            agent.notify(method, step.get("params").cloned().unwrap_or(Value::Null));
        } else if let Some(method) = step.get("request").and_then(Value::as_str) {
            let answer = agent.request(method, step.get("params").cloned().unwrap_or(Value::Null));
            if let Some(log) = step.get("log").and_then(Value::as_str) {
                append_line(log, &answer.to_string());
            }
            if step.get("silent") != Some(&Value::Bool(true)) {
                agent.text_chunk(session, &format!("{method}: {answer}\n"));
            }
        } else if let Some(method) = step.get("requestAsync").and_then(Value::as_str) {
            let (agent, session) = (Arc::clone(agent), session.to_owned());
            let (method, params) = (
                method.to_owned(),
                step.get("params").cloned().unwrap_or(Value::Null),
            );
            let silent = step.get("silent") == Some(&Value::Bool(true));
            pending_requests.push(std::thread::spawn(move || {
                let answer = agent.request(&method, params);
                if !silent {
                    agent.text_chunk(&session, &format!("{method}: {answer}\n"));
                }
            }));
        } else if step.get("join") == Some(&Value::Bool(true)) {
            for request in pending_requests.drain(..) {
                let _ = request.join();
            }
        } else if let Some(path) = step.get("waitFor").and_then(Value::as_str) {
            // Until the test creates `path` (bounded), so a later step follows what it saw.
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !std::path::Path::new(path).exists() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
        } else if let Some(file) = step.get("appendFile").and_then(Value::as_str) {
            if let Ok(mut out) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(file)
            {
                for entry in step
                    .get("lines")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let _ = writeln!(out, "{entry}");
                }
            }
        } else if let Some(code) = step.get("exit").and_then(Value::as_i64) {
            std::process::exit(code as i32);
        } else if let Some(error) = step.get("error") {
            agent.cancelled.lock().unwrap().remove(session);
            agent.write(json!({"jsonrpc": "2.0", "id": id, "error": error}));
            return false;
        } else if step.get("hang") == Some(&Value::Bool(true)) {
            if cancel_rx.recv().is_ok() {
                agent.respond(id, json!({"stopReason": "cancelled"}));
            }
            return false;
        }
    }
    !answered
}
