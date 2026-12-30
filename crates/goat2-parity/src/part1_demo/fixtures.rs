use std::collections::HashSet;
use std::path::Path;

use serde_json::{Value, json};

pub(super) fn read_lines(path: &Path) -> Result<Vec<Value>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).map_err(|e| e.to_string()))
        .collect()
}

/// The recording's app-server sessions (records between runtime_exit records), header excluded.
pub(super) fn sessions(lines: &[Value]) -> Vec<Vec<Value>> {
    let mut out = vec![Vec::new()];
    for line in lines.iter().skip(1) {
        if line["type"] == "runtime_exit" {
            out.push(Vec::new());
        } else {
            out.last_mut().unwrap().push(line.clone());
        }
    }
    out.retain(|s| !s.is_empty());
    out
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// A copy of a session with every native id (thread, turn, item uuids) replaced by a copy-specific
/// one, except the ids in keep; the same old id maps to the same new id within the copy.
pub(super) fn remap(session: &[Value], copy: u32, keep: &HashSet<String>) -> Vec<Value> {
    fn walk(v: &mut Value, copy: u32, keep: &HashSet<String>) {
        match v {
            Value::String(s) if is_uuid(s) && !keep.contains(s.as_str()) => {
                *s = format!("{:08x}{}", 0xd0a0_0000u32 + copy, &s[8..]);
            }
            Value::Array(items) => items.iter_mut().for_each(|x| walk(x, copy, keep)),
            Value::Object(map) => map.values_mut().for_each(|x| walk(x, copy, keep)),
            _ => {}
        }
    }
    session
        .iter()
        .map(|r| {
            let mut r = r.clone();
            walk(&mut r, copy, keep);
            r
        })
        .collect()
}

/// The native thread a session starts or resumes (the id in the thread/start or thread/resume
/// response).
pub(super) fn native_thread(session: &[Value]) -> Option<String> {
    let open = session.iter().find(|r| {
        r["type"] == "expect_outbound"
            && matches!(
                r["frame"]["method"].as_str(),
                Some("thread/start" | "thread/resume")
            )
    })?;
    let id = &open["frame"]["id"];
    session
        .iter()
        .find(|r| {
            r["type"] == "emit_inbound"
                && r["frame"].get("method").is_none()
                && &r["frame"]["id"] == id
        })
        .and_then(|r| {
            r["frame"]["result"]["thread"]["id"]
                .as_str()
                .map(str::to_owned)
        })
}

pub(super) fn turn_text(session: &[Value]) -> Vec<String> {
    session
        .iter()
        .filter(|r| {
            r["type"] == "expect_outbound"
                && matches!(
                    r["frame"]["method"].as_str(),
                    Some("turn/start" | "turn/steer")
                )
        })
        .map(|r| {
            r["frame"]["params"]["input"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|i| i["text"].as_str())
                        .collect::<String>()
                })
                .unwrap_or_default()
        })
        .collect()
}

pub(super) fn write_transcript(
    path: &Path,
    header: &Value,
    sessions: &[Vec<Value>],
    workspace: &Path,
) -> Result<(), String> {
    let mut out = String::new();
    out.push_str(&header.to_string());
    out.push('\n');
    for s in sessions {
        for r in s {
            out.push_str(&r.to_string());
            out.push('\n');
        }
        out.push_str(&json!({"type": "runtime_exit", "status": "success"}).to_string());
        out.push('\n');
    }
    let bytes =
        crate::goat2_runner::materialize_transcript(out.as_bytes(), &workspace.to_string_lossy())?;
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

/// The first turn of a session: from its turn/start request to the end.
pub(super) fn split_first_turn(session: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let at = session
        .iter()
        .position(|r| r["type"] == "expect_outbound" && r["frame"]["method"] == "turn/start")
        .unwrap_or(session.len());
    (session[..at].to_vec(), session[at..].to_vec())
}

/// Mark a turn's turn/start text as written by the host: the fake checks that it contains each
/// of these strings instead of comparing it whole, and reports the text it got.
pub(super) fn host_text(turn: &mut [Value], contains: &[&str]) {
    assert!(
        !contains.is_empty(),
        "a host-written text needs an expected part"
    );
    for r in turn.iter_mut() {
        if r["type"] == "expect_outbound" && r["frame"]["method"] == "turn/start" {
            r["hostTextContains"] = json!(contains);
        }
    }
}

/// Replace a session's recorded answer: the item texts equal to it, and the streamed deltas (the
/// first carries the new answer, the rest are emptied).
pub(super) fn set_answer(session: &mut [Value], from: &str, to: &str) {
    replace_str(session, from, to);
    let mut first = true;
    for r in session.iter_mut() {
        if r["type"] == "emit_inbound" && r["frame"]["method"] == "item/agentMessage/delta" {
            r["frame"]["params"]["delta"] = json!(if first { to } else { "" });
            first = false;
        }
    }
}

/// Insert a goat_mcp_call record right after the turn's turn/started notification.
pub(super) fn with_mcp_call(turn: &[Value], name: &str, arguments: Value) -> Vec<Value> {
    let mut out = Vec::new();
    let mut done = false;
    for r in turn {
        out.push(r.clone());
        if !done && r["type"] == "emit_inbound" && r["frame"]["method"] == "turn/started" {
            out.push(json!({"type": "goat_mcp_call", "name": name, "arguments": arguments}));
            done = true;
        }
    }
    out
}

pub(super) fn model_of(header: &Value) -> String {
    header["metadata"]["model"]
        .as_str()
        .unwrap_or("gpt-5.4")
        .to_owned()
}

pub(super) fn replace_str(session: &mut [Value], from: &str, to: &str) {
    fn walk(v: &mut Value, from: &str, to: &str) {
        match v {
            Value::String(s) if s == from => *s = to.to_owned(),
            Value::Array(items) => items.iter_mut().for_each(|x| walk(x, from, to)),
            Value::Object(map) => map.values_mut().for_each(|x| walk(x, from, to)),
            _ => {}
        }
    }
    session.iter_mut().for_each(|r| walk(r, from, to));
}

pub(super) fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if v.is_empty() {
        return f64::NAN;
    }
    let m = v.len() / 2;
    if v.len() % 2 == 1 {
        v[m]
    } else {
        (v[m - 1] + v[m]) / 2.0
    }
}

/// A log line reduced to what the evidence needs.
pub(super) fn brief(line: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for k in [
        "seq",
        "type",
        "inputId",
        "runId",
        "mode",
        "outcome",
        "reason",
        "as",
        "status",
        "childThreadId",
        "inputIds",
    ] {
        if let Some(v) = line.get(k) {
            out.insert(k.into(), v.clone());
        }
    }
    if let Some(from) = line.get("from") {
        out.insert("from".into(), from.clone());
    }
    if let Some(text) = line.get("text").and_then(Value::as_str) {
        out.insert(
            "text".into(),
            text.chars().take(160).collect::<String>().into(),
        );
    }
    if line["type"] == "item.completed" {
        out.insert(
            "item".into(),
            json!({
                "type": line["item"]["type"],
                "text": line["item"]["text"].as_str().map(|t| t.chars().take(120).collect::<String>())
            }),
        );
    }
    Value::Object(out)
}
