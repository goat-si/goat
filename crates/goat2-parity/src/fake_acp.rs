//! Strict, ordered replay of a recorded ACP agent session, after GOAT 1's
//! apps/server/scripts/acp-replay-agent.ts (916b5ccc1b2).
//!
//! The transcript uses this crate's ndjson replay records (crate::transcript) with ACP logical
//! frames, as in v1: `{"kind": "request" | "notification" | "response", "method", "params"?,
//! "result"?, "error"?}`. An `expect_outbound` frame is what GOAT sends to the agent and an
//! `emit_inbound` frame what the agent answers. Expected values match as in v1 (`"<any>"` matches
//! any value, `<any>` inside a string any run of text, objects need the same keys). A
//! `runtime_exit` ends the session one agent process serves: process N (claim N) replays
//! session N. Responses pair with GOAT's open requests of the same method, first in first out;
//! the agent's own requests get ids 1, 2, ... and GOAT's replies are matched back by id.
//!
//! Additions for GOAT 2: `textContains`/`textExcludes` on an `expect_outbound` check the text of
//! the frame GOAT sent (each needle in, or in none of, its string values), so a recording can say
//! what a prompt must and must not carry without pinning host-written text whole. The response to
//! `session/prompt` (the end of a turn) waits for the runner's release, as the fake codex holds
//! `turn/completed` (crate::fake_codex::take_completion).
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;
use serde_json::{Value, json};

use crate::transcript::{self, ExitStatus, Record};

/// The method whose response ends a turn: held until the runner releases it.
pub const TURN_END: &str = "session/prompt";
/// GOAT's request to stop the running turn: the turn end after it is not held.
pub const CANCEL: &str = "session/cancel";

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Expect {
        frame: Value,
        contains: Vec<String>,
        excludes: Vec<String>,
    },
    Emit {
        frame: Value,
    },
    /// GOAT may stop the agent process from here on (transcript `process_may_stop`).
    MayStop,
}

/// The sessions of an ACP recording (runtime_exit-separated, empty ones dropped).
pub fn sessions(bytes: &[u8]) -> Result<Vec<Vec<Entry>>, String> {
    let records = transcript::parse(bytes).map_err(|e| e.to_string())?;
    let mut segments: Vec<Vec<Entry>> = vec![Vec::new()];
    for (line, record) in records.into_iter().enumerate() {
        let line = line + 1;
        match record {
            Record::Start { protocol, .. } if protocol != "acp" => {
                return Err(format!("line {line}: protocol {protocol:?} is not acp"));
            }
            Record::Start { .. } => {}
            Record::ExpectOutbound {
                frame,
                host_text_contains,
                text_contains,
                text_excludes,
                ..
            } => {
                if host_text_contains.is_some() {
                    return Err(format!(
                        "line {line}: hostTextContains is a codex record field; use textContains"
                    ));
                }
                check_logical(&frame).map_err(|e| format!("line {line}: {e}"))?;
                segments.last_mut().expect("one").push(Entry::Expect {
                    frame,
                    contains: text_contains.unwrap_or_default(),
                    excludes: text_excludes.unwrap_or_default(),
                });
            }
            Record::EmitInbound { frame, .. } => {
                check_logical(&frame).map_err(|e| format!("line {line}: {e}"))?;
                segments
                    .last_mut()
                    .expect("one")
                    .push(Entry::Emit { frame });
            }
            // v1 refuses a recorded error exit (acp-replay-agent.ts:233-237): GOAT would see the
            // agent die, which this replay does not act out.
            Record::RuntimeExit {
                status: ExitStatus::Error,
                ..
            } => {
                return Err(format!(
                    "line {line}: a recorded runtime_exit with status error is not replayed"
                ));
            }
            Record::RuntimeExit { .. } => segments.push(Vec::new()),
            Record::GoatMcpCall { .. } => {
                return Err(format!(
                    "line {line}: goat_mcp_call is not replayed by the ACP agent"
                ));
            }
            Record::ProcessMayStop { reason } => {
                if reason.trim().is_empty() {
                    return Err(format!("line {line}: process_may_stop names its reason"));
                }
                if let Some(segment) = segments.last_mut() {
                    segment.push(Entry::MayStop);
                }
            }
        }
    }
    segments.retain(|s| !s.is_empty());
    if segments.is_empty() {
        return Err("the ACP recording has no frames".into());
    }
    Ok(segments)
}

/// How many agent processes a full replay needs (one report each).
pub fn claim_count(transcript: &Path) -> Result<usize, String> {
    Ok(sessions(&fs::read(transcript).map_err(|e| e.to_string())?)?.len())
}

fn check_logical(frame: &Value) -> Result<(), String> {
    let kind = frame.get("kind").and_then(Value::as_str);
    let method = frame.get("method").and_then(Value::as_str);
    match (kind, method) {
        (Some("request" | "notification" | "response"), Some(m)) if !m.is_empty() => Ok(()),
        _ => Err(format!(
            "not an ACP logical frame (kind request|notification|response and a method): {frame}"
        )),
    }
}

/// v1 `matchesExpected`.
pub fn matches(expected: &Value, actual: &Value) -> bool {
    match (expected, actual) {
        (Value::String(any), _) if any == "<any>" => true,
        (Value::String(want), Value::String(got)) => {
            if !want.contains("<any>") {
                return want == got;
            }
            let mut offset = 0;
            for part in want.split("<any>") {
                match got[offset..].find(part) {
                    Some(at) => offset += at + part.len(),
                    None => return false,
                }
            }
            true
        }
        (Value::Array(want), Value::Array(got)) => {
            want.len() == got.len() && want.iter().zip(got).all(|(w, g)| matches(w, g))
        }
        (Value::Object(want), Value::Object(got)) => {
            want.len() == got.len()
                && want
                    .iter()
                    .all(|(k, w)| got.get(k).is_some_and(|g| matches(w, g)))
        }
        _ => expected == actual,
    }
}

fn strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(s) => out.push(s),
        Value::Array(values) => values.iter().for_each(|v| strings(v, out)),
        Value::Object(values) => values.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

/// Why the frame's text breaks a textContains/textExcludes check, if it does.
pub fn text_problem(actual: &Value, contains: &[String], excludes: &[String]) -> Option<String> {
    let mut texts = Vec::new();
    strings(actual, &mut texts);
    if let Some(missing) = contains
        .iter()
        .find(|needle| !texts.iter().any(|t| t.contains(needle.as_str())))
    {
        return Some(format!("the frame's text lacks {missing:?}"));
    }
    excludes
        .iter()
        .find(|needle| texts.iter().any(|t| t.contains(needle.as_str())))
        .map(|found| format!("the frame's text carries {found:?}"))
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Entries of the session replayed so far: expected frames GOAT sent as recorded, and
    /// emitted frames written to GOAT (a queued frame, such as a held turn end, is not).
    pub consumed: usize,
    /// Every entry of the session (expected and emitted), and how many are consumed: the runner
    /// calls the stream consumed only when the two are equal, so a recorded answer that was
    /// never delivered fails it.
    pub significant_total: usize,
    pub significant_consumed: usize,
    pub outbound_checked: usize,
    pub mismatches: Vec<String>,
}

/// One agent process's replay of its claimed session.
pub struct Replay {
    entries: Vec<Entry>,
    cursor: usize,
    claim: usize,
    dir: PathBuf,
    stopped: bool,
    /// GOAT sent `session/cancel` and the turn it stops has not ended yet.
    cancelled: bool,
    next_agent_id: u64,
    /// The replay passed a `process_may_stop` point: a close after it is no mismatch.
    may_stop: bool,
    /// GOAT's open requests by method, in arrival order.
    client_requests: BTreeMap<String, VecDeque<Value>>,
    /// The agent's open requests: id -> method.
    agent_requests: BTreeMap<String, String>,
    pub report: Report,
}

/// What the process should do next.
#[derive(Debug, PartialEq)]
pub enum Out {
    /// Write this JSON-RPC message to stdout.
    Send(Value),
    /// The next message ends a turn: write it only once the runner allows it.
    HoldTurnEnd(Value),
}

impl Replay {
    /// Take the next free claim in `dir` and replay its session. Err when every session of the
    /// recording is taken: the report of that claim then says "more engine sessions".
    pub fn open(transcript: &Path, dir: &Path) -> Result<Self, String> {
        let sessions = sessions(&fs::read(transcript).map_err(|e| e.to_string())?)?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut claim = 0;
        loop {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dir.join(format!("claim-{claim}")))
            {
                Ok(_) => break,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => claim += 1,
                Err(e) => return Err(format!("claim: {e}")),
            }
        }
        let mut replay = Self {
            entries: Vec::new(),
            cursor: 0,
            claim,
            dir: dir.to_path_buf(),
            stopped: false,
            cancelled: false,
            may_stop: false,
            next_agent_id: 1,
            client_requests: BTreeMap::new(),
            agent_requests: BTreeMap::new(),
            report: Report::default(),
        };
        match sessions.into_iter().nth(claim) {
            Some(entries) => {
                replay.report.significant_total = entries
                    .iter()
                    .filter(|e| !matches!(e, Entry::MayStop))
                    .count();
                replay.entries = entries;
            }
            None => {
                replay.stopped = true;
                replay.report.mismatches.push(format!(
                    "agent process {claim} has no recorded session (the recording has {claim})"
                ));
            }
        }
        replay.write_report()?;
        Ok(replay)
    }

    pub fn claim(&self) -> usize {
        self.claim
    }

    /// Every recorded entry replayed and delivered, and no mismatch.
    pub fn done(&self) -> bool {
        !self.stopped
            && self.cursor == self.entries.len()
            && self.report.significant_consumed == self.report.significant_total
    }

    /// The process wrote one emitted frame (from [Self::flush] or [Self::handle]) to GOAT.
    pub fn delivered(&mut self) {
        self.report.consumed += 1;
        self.report.significant_consumed += 1;
    }

    /// GOAT's side ended with emitted frames still queued (a turn end the runner never
    /// released, or one GOAT stopped reading before): the recording was not delivered whole.
    pub fn undelivered(&mut self, queued: usize) {
        if queued > 0 {
            self.report.mismatches.push(format!(
                "{queued} recorded frame(s) were never delivered to GOAT (a held turn end included)"
            ));
        }
    }

    pub fn write_report(&self) -> Result<(), String> {
        // Past a stop point the process may be killed at any moment (no `closed` then), so every
        // report written from there on already leaves the rest of the session out.
        let mut report = self.report.clone();
        if self.may_stop && !self.stopped {
            report.significant_total -= self.entries[self.cursor..]
                .iter()
                .filter(|e| !matches!(e, Entry::MayStop))
                .count();
        }
        let tmp = self
            .dir
            .join(format!(".report-{}-{}.tmp", self.claim, std::process::id()));
        fs::write(
            &tmp,
            serde_json::to_vec(&report).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        fs::rename(tmp, self.dir.join(format!("report-{}.json", self.claim)))
            .map_err(|e| e.to_string())
    }

    fn fail(&mut self, detail: String) {
        if !self.stopped {
            self.stopped = true;
            self.report
                .mismatches
                .push(redact(&format!("entry {}: {detail}", self.cursor + 1)));
        }
    }

    /// The emits from the cursor up to the next expected frame (the agent's first words when
    /// called before any input).
    pub fn flush(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        while !self.stopped {
            self.pass_stop_points();
            let Some(Entry::Emit { frame }) = self.entries.get(self.cursor).cloned() else {
                break;
            };
            let method = frame["method"].as_str().unwrap_or_default().to_owned();
            let mut message = json!({"jsonrpc": "2.0"});
            for key in ["params", "result", "error"] {
                if let Some(value) = frame.get(key) {
                    message[key] = value.clone();
                }
            }
            match frame["kind"].as_str() {
                Some("notification") => {
                    message["method"] = json!(method);
                    out.push(Out::Send(message));
                }
                Some("request") => {
                    let id = self.next_agent_id;
                    self.next_agent_id += 1;
                    self.agent_requests.insert(id.to_string(), method.clone());
                    message["id"] = json!(id);
                    message["method"] = json!(method);
                    out.push(Out::Send(message));
                }
                _ => {
                    let Some(id) = self
                        .client_requests
                        .get_mut(&method)
                        .and_then(VecDeque::pop_front)
                    else {
                        self.fail(format!("no open GOAT request {method} to answer"));
                        break;
                    };
                    message["id"] = id;
                    // A turn end GOAT asked for with session/cancel answers it at once; any
                    // other waits for the runner, so commands meant for a running turn reach it.
                    out.push(
                        if method == TURN_END && !std::mem::take(&mut self.cancelled) {
                            Out::HoldTurnEnd(message)
                        } else {
                            Out::Send(message)
                        },
                    );
                }
            }
            self.cursor += 1;
        }
        out
    }

    /// One JSON-RPC message from GOAT: checked against the next expected frame, then the
    /// recorded answer up to the next expected frame.
    pub fn handle(&mut self, message: &Value) -> Vec<Out> {
        if self.stopped {
            return refuse(message);
        }
        let Some(actual) = self.logical(message) else {
            self.fail(format!("could not identify GOAT's ACP frame {message}"));
            return Vec::new();
        };
        self.report.outbound_checked += 1;
        self.pass_stop_points();
        let problem = match self.entries.get(self.cursor) {
            Some(Entry::Expect {
                frame,
                contains,
                excludes,
            }) => {
                if !matches(frame, &actual) {
                    Some(format!("GOAT sent {actual}, the recording expects {frame}"))
                } else {
                    text_problem(&actual, contains, excludes)
                        .map(|p| format!("{} {}: {p}", actual["kind"], actual["method"]))
                }
            }
            Some(Entry::Emit { .. }) => Some(format!("GOAT sent {actual} before the agent's turn")),
            Some(Entry::MayStop) => Some(format!("GOAT sent {actual} at a stop point")),
            None => Some(format!("GOAT sent {actual} after the recording ended")),
        };
        if let Some(problem) = problem {
            self.fail(problem);
            return refuse(message);
        }
        let method = actual["method"].as_str().unwrap_or_default().to_owned();
        if method == CANCEL {
            self.cancelled = true;
        }
        match actual["kind"].as_str() {
            Some("request") => self
                .client_requests
                .entry(method)
                .or_default()
                .push_back(message["id"].clone()),
            Some("response") => {
                self.agent_requests.remove(&id_key(&message["id"]));
            }
            _ => {}
        }
        self.cursor += 1;
        self.report.consumed += 1;
        self.report.significant_consumed += 1;
        self.flush()
    }

    fn logical(&self, message: &Value) -> Option<Value> {
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            let notification = matches!(message.get("id"), None | Some(Value::Null));
            let mut frame = json!({
                "kind": if notification { "notification" } else { "request" },
                "method": method,
            });
            if let Some(params) = message.get("params") {
                frame["params"] = params.clone();
            }
            return Some(frame);
        }
        let method = self.agent_requests.get(&id_key(message.get("id")?))?;
        let mut frame = json!({"kind": "response", "method": method});
        for key in ["result", "error"] {
            if let Some(value) = message.get(key) {
                frame[key] = value.clone();
            }
        }
        Some(frame)
    }

    /// Moves the cursor past `process_may_stop` points, remembering one was passed.
    fn pass_stop_points(&mut self) {
        while matches!(self.entries.get(self.cursor), Some(Entry::MayStop)) {
            self.may_stop = true;
            self.cursor += 1;
        }
    }

    /// GOAT closed the agent's input: a session cut short is a mismatch, unless the replay
    /// passed a `process_may_stop` point (the rest of the session then never happened).
    pub fn closed(&mut self) {
        self.pass_stop_points();
        if !self.stopped && self.may_stop && self.cursor < self.entries.len() {
            let left = self.entries[self.cursor..]
                .iter()
                .filter(|e| !matches!(e, Entry::MayStop))
                .count();
            self.report.significant_total -= left;
            self.cursor = self.entries.len();
            return;
        }
        if !self.stopped && self.cursor < self.entries.len() {
            self.fail("GOAT closed the agent before the recording ended".into());
        }
    }
}

fn id_key(id: &Value) -> String {
    match id {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// GOAT's MCP bearer (session/new hands it to the agent's MCP bridge) as `Bearer ***`, so no
/// report, trace or frame log keeps it.
pub fn redact(text: &str) -> String {
    const MARK: &str = "Bearer ";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(MARK) {
        out.push_str(&rest[..at + MARK.len()]);
        rest = &rest[at + MARK.len()..];
        let end = rest
            .find(|c: char| {
                !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '+' | '/' | '='))
            })
            .unwrap_or(rest.len());
        if end > 0 {
            out.push_str("***");
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// v1 answers a request it cannot replay with an internal error, so GOAT never waits on it.
fn refuse(message: &Value) -> Vec<Out> {
    match (message.get("method"), message.get("id")) {
        (Some(_), Some(id)) if !id.is_null() => vec![Out::Send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32603, "message": "ACP replay frame mismatch"},
        }))],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_like_v1() {
        assert!(matches(&json!("<any>"), &json!({"a": 1})));
        assert!(matches(&json!("a<any>c"), &json!("abbbc")));
        assert!(!matches(&json!("a<any>c"), &json!("ab")));
        assert!(matches(&json!({"a": [1, "<any>"]}), &json!({"a": [1, 2]})));
        assert!(!matches(&json!({"a": 1}), &json!({"a": 1, "b": 2})));
        assert!(!matches(&json!([1]), &json!([1, 2])));
    }

    #[test]
    fn text_checks_name_what_is_wrong() {
        let frame = json!({"params": {"prompt": [{"text": "use goat_describe"}]}});
        assert_eq!(
            text_problem(&frame, &["goat_describe".into()], &["search_tool".into()]),
            None
        );
        assert!(text_problem(&frame, &["search_tool".into()], &[]).is_some());
        assert!(text_problem(&frame, &[], &["goat_".into()]).is_some());
    }

    #[test]
    fn bearer_tokens_never_reach_a_report() {
        assert_eq!(
            redact(r#"{"value":"Bearer 53c9ab-x.y"},"Bearer ""#),
            r#"{"value":"Bearer ***"},"Bearer ""#
        );
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "goat2-parity-fake-acp-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn transcript(dir: &Path) -> PathBuf {
        let lines = [
            json!({"type": "transcript_start", "provider": "fx", "protocol": "acp", "version": "1", "scenario": "unit"}),
            json!({"type": "expect_outbound", "frame": {"kind": "request", "method": "session/prompt", "params": "<any>"}, "textExcludes": ["search_tool"]}),
            json!({"type": "emit_inbound", "frame": {"kind": "notification", "method": "session/update", "params": {"n": 1}}}),
            json!({"type": "emit_inbound", "frame": {"kind": "response", "method": "session/prompt", "result": {"stopReason": "end_turn"}}}),
            json!({"type": "runtime_exit", "status": "success"}),
            json!({"type": "expect_outbound", "frame": {"kind": "request", "method": "initialize", "params": "<any>"}}),
        ];
        let path = dir.join("t.ndjson");
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn replays_one_session_per_claim_and_holds_the_turn_end() {
        let dir = scratch("claims");
        let path = transcript(&dir);
        assert_eq!(claim_count(&path).unwrap(), 2);
        let mut first = Replay::open(&path, &dir).unwrap();
        assert_eq!(first.claim(), 0);
        assert!(first.flush().is_empty());
        let out = first.handle(&json!({"jsonrpc": "2.0", "id": "p1", "method": "session/prompt", "params": {"prompt": [{"text": "hi"}]}}));
        assert_eq!(
            out,
            vec![
                Out::Send(
                    json!({"jsonrpc": "2.0", "method": "session/update", "params": {"n": 1}})
                ),
                Out::HoldTurnEnd(
                    json!({"jsonrpc": "2.0", "id": "p1", "result": {"stopReason": "end_turn"}})
                ),
            ]
        );
        // Queued is not delivered: the session is done only once both frames are written.
        assert!(!first.done());
        first.delivered();
        first.delivered();
        assert!(first.done());
        let second = Replay::open(&path, &dir).unwrap();
        assert_eq!(second.claim(), 1);
        let third = Replay::open(&path, &dir).unwrap();
        assert!(!third.report.mismatches.is_empty());
        third.write_report().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    /// Review r1 P1: a turn end still held when GOAT closes the agent leaves the session
    /// unconsumed and named, so the runner never reports the stream consumed.
    #[test]
    fn a_turn_end_held_at_shutdown_leaves_the_session_unconsumed() {
        let dir = scratch("held");
        let path = transcript(&dir);
        let mut replay = Replay::open(&path, &dir).unwrap();
        let out = replay
            .handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/prompt", "params": {}}));
        assert!(matches!(out.last(), Some(Out::HoldTurnEnd(_))));
        replay.delivered(); // the session/update; the turn end stays held
        replay.closed();
        replay.undelivered(1);
        assert!(!replay.done());
        assert_eq!(
            (
                replay.report.significant_consumed,
                replay.report.significant_total
            ),
            (2, 3)
        );
        assert!(
            replay.report.mismatches[0].contains("never delivered"),
            "{:?}",
            replay.report.mismatches
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// The turn end that answers session/cancel goes out at once (the runner's release may come
    /// after GOAT has stopped the agent); a natural turn end stays held.
    #[test]
    fn the_turn_end_after_a_cancel_is_not_held() {
        let dir = scratch("cancel");
        let path = dir.join("c.ndjson");
        let lines = [
            json!({"type": "transcript_start", "provider": "fx", "protocol": "acp", "version": "1", "scenario": "unit"}),
            json!({"type": "expect_outbound", "frame": {"kind": "request", "method": "session/prompt", "params": "<any>"}}),
            json!({"type": "expect_outbound", "frame": {"kind": "notification", "method": "session/cancel", "params": "<any>"}}),
            json!({"type": "emit_inbound", "frame": {"kind": "response", "method": "session/prompt", "result": {"stopReason": "cancelled"}}}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        fs::write(&path, text).unwrap();
        let mut replay = Replay::open(&path, &dir).unwrap();
        assert!(
            replay
                .handle(
                    &json!({"jsonrpc": "2.0", "id": 4, "method": "session/prompt", "params": {}})
                )
                .is_empty()
        );
        let out =
            replay.handle(&json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {}}));
        assert_eq!(
            out,
            vec![Out::Send(
                json!({"jsonrpc": "2.0", "id": 4, "result": {"stopReason": "cancelled"}})
            )]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn runtime_exits_separate_sessions_and_an_error_exit_is_refused() {
        let start = r#"{"type":"transcript_start","provider":"fx","protocol":"acp","version":"1","scenario":"s"}"#;
        let expect = r#"{"type":"expect_outbound","frame":{"kind":"request","method":"initialize","params":"<any>"}}"#;
        let exit = |status: &str| format!(r#"{{"type":"runtime_exit","status":"{status}"}}"#);
        let text = |status: &str| format!("{start}\n{expect}\n{}\n{expect}\n", exit(status));
        assert_eq!(sessions(text("success").as_bytes()).unwrap().len(), 2);
        assert_eq!(sessions(text("cancelled").as_bytes()).unwrap().len(), 2);
        let refused = sessions(text("error").as_bytes()).unwrap_err();
        assert!(refused.contains("status error"), "{refused}");
    }

    #[test]
    fn a_frame_off_the_recording_is_refused_and_reported() {
        let dir = scratch("refuse");
        let path = transcript(&dir);
        let mut replay = Replay::open(&path, &dir).unwrap();
        let out = replay.handle(&json!({"jsonrpc": "2.0", "id": 7, "method": "session/prompt", "params": {"prompt": [{"text": "use search_tool"}]}}));
        assert_eq!(
            out,
            vec![Out::Send(
                json!({"jsonrpc": "2.0", "id": 7, "error": {"code": -32603, "message": "ACP replay frame mismatch"}})
            )]
        );
        assert!(replay.report.mismatches[0].contains("carries \"search_tool\""));
        assert!(!replay.done());
        // Stopped: later frames are refused without a second mismatch.
        replay.handle(&json!({"jsonrpc": "2.0", "id": 8, "method": "initialize"}));
        assert_eq!(replay.report.mismatches.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
