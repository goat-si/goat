//! Strict, ordered replay of a recorded Claude Code session over its stream-json stdio protocol
//! (and of a Pi RPC session, see [PI_PROTOCOL]),
//! the one GOAT 2's Claude driver speaks (goat2-engine-claude: `--input-format stream-json
//! --output-format stream-json`, launch/build.rs). Each line either side writes is one JSON
//! object; the transcript keeps them whole (protocol `claude.stream-json`).
//!
//! An `expect_outbound` frame is a line GOAT writes (a `user` message, a `control_request`,
//! a `control_response` to Claude's own request) and matches as in crate::fake_acp (`"<any>"`,
//! `<any>` inside strings, `textContains`/`textExcludes`). An `emit_inbound` frame is a line
//! Claude writes; any string `"$request:<subtype>"` in it becomes the id of GOAT's oldest open
//! `control_request` of that subtype, so a `control_response` answers the request GOAT really
//! sent. A `result` line ends a turn: it waits for the runner's release (as the fake codex holds
//! `turn/completed`), unless GOAT asked for it with an `interrupt` control request. A
//! `process_may_stop` record and `runtime_exit` work as in crate::fake_acp.
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

use crate::fake_acp::{Out, Report, matches, redact, text_problem};
use crate::transcript::{self, ExitStatus, Record};

/// The protocol name a Claude recording's `transcript_start` carries.
pub const PROTOCOL: &str = "claude.stream-json";
/// The protocol name of a Pi recording: Pi's `--mode rpc` JSON lines (goat2-engine-sdk pi), which
/// this replay serves the same way. A GOAT command `{"id", "type"}` is an open request of its
/// type (`"$request:<type>"` answers it), `agent_settled` ends a turn, and `abort` stops one.
pub const PI_PROTOCOL: &str = "pi.rpc";

/// Which line protocol a recording speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Claude,
    Pi,
}

impl Dialect {
    fn of(protocol: &str) -> Option<Self> {
        match protocol {
            PROTOCOL => Some(Self::Claude),
            PI_PROTOCOL => Some(Self::Pi),
            _ => None,
        }
    }

    /// The key a GOAT request line is answered by: a Claude `control_request`'s subtype, a Pi
    /// command's type. None for a line GOAT expects no answer to.
    fn request_key(self, line: &Value) -> Option<String> {
        match self {
            Self::Claude => (line["type"] == "control_request").then(|| {
                line["request"]["subtype"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            }),
            Self::Pi => line
                .get("id")
                .filter(|id| !id.is_null())
                .and(line["type"].as_str())
                .map(str::to_owned),
        }
    }

    fn stops_turn(self, key: &str) -> bool {
        match self {
            Self::Claude => key == "interrupt",
            Self::Pi => key == "abort",
        }
    }

    fn ends_turn(self, line: &Value) -> bool {
        let kind = line.get("type").and_then(Value::as_str);
        match self {
            Self::Claude => kind == Some("result"),
            Self::Pi => kind == Some("agent_settled"),
        }
    }
}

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
    MayStop,
}

/// The sessions of a Claude recording (`runtime_exit`-separated, empty ones dropped).
pub fn sessions(bytes: &[u8]) -> Result<Vec<Vec<Entry>>, String> {
    Ok(dialect_sessions(bytes)?.1)
}

fn dialect_sessions(bytes: &[u8]) -> Result<(Dialect, Vec<Vec<Entry>>), String> {
    let records = transcript::parse(bytes).map_err(|e| e.to_string())?;
    let mut dialect = Dialect::Claude;
    let mut segments: Vec<Vec<Entry>> = vec![Vec::new()];
    for (line, record) in records.into_iter().enumerate() {
        let line = line + 1;
        let segment = segments.last_mut().ok_or("no segment")?;
        match record {
            Record::Start { protocol, .. } => {
                dialect = Dialect::of(&protocol).ok_or_else(|| {
                    format!("line {line}: protocol {protocol:?} is not {PROTOCOL} or {PI_PROTOCOL}")
                })?;
            }
            Record::ExpectOutbound {
                frame,
                host_text_contains,
                text_contains,
                text_excludes,
                ..
            } => {
                if host_text_contains.is_some() {
                    return Err(format!(
                        "line {line}: hostTextContains is a codex record field"
                    ));
                }
                check_line(&frame).map_err(|e| format!("line {line}: {e}"))?;
                segment.push(Entry::Expect {
                    frame,
                    contains: text_contains.unwrap_or_default(),
                    excludes: text_excludes.unwrap_or_default(),
                });
            }
            Record::EmitInbound { frame, .. } => {
                check_line(&frame).map_err(|e| format!("line {line}: {e}"))?;
                segment.push(Entry::Emit { frame });
            }
            Record::ProcessMayStop { reason } => {
                if reason.trim().is_empty() {
                    return Err(format!("line {line}: process_may_stop names its reason"));
                }
                segment.push(Entry::MayStop);
            }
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
                    "line {line}: goat_mcp_call is not replayed by Claude"
                ));
            }
        }
    }
    segments.retain(|s| !s.is_empty());
    if segments.is_empty() {
        return Err("the recording has no frames".into());
    }
    Ok((dialect, segments))
}

/// How many Claude processes a full replay needs (one report each).
pub fn claim_count(transcript: &Path) -> Result<usize, String> {
    Ok(sessions(&fs::read(transcript).map_err(|e| e.to_string())?)?.len())
}

fn check_line(frame: &Value) -> Result<(), String> {
    match frame.get("type").and_then(Value::as_str) {
        Some(kind) if !kind.is_empty() => Ok(()),
        _ => Err(format!(
            "not a stream-json line (an object with a type): {frame}"
        )),
    }
}

/// One Claude process replaying one recorded session.
#[derive(Debug)]
pub struct Replay {
    dialect: Dialect,
    entries: Vec<Entry>,
    cursor: usize,
    claim: usize,
    dir: PathBuf,
    stopped: bool,
    /// GOAT sent an `interrupt` control request and the turn it stops has not ended yet.
    interrupted: bool,
    may_stop: bool,
    /// Emitted lines queued and not yet written, oldest first: whether each comes after a stop
    /// point (GOAT may stop Claude before it is written).
    queued: VecDeque<bool>,
    /// GOAT's open control requests by subtype, oldest first.
    open_requests: BTreeMap<String, VecDeque<Value>>,
    pub report: Report,
}

impl Replay {
    /// Take the next free claim in `dir` and replay its session.
    pub fn open(transcript: &Path, dir: &Path) -> Result<Self, String> {
        let (dialect, sessions) =
            dialect_sessions(&fs::read(transcript).map_err(|e| e.to_string())?)?;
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
            dialect,
            entries: Vec::new(),
            cursor: 0,
            claim,
            dir: dir.to_path_buf(),
            stopped: false,
            interrupted: false,
            may_stop: false,
            queued: VecDeque::new(),
            open_requests: BTreeMap::new(),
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
                    "process {claim} has no recorded session (the recording has {claim})"
                ));
            }
        }
        replay.write_report()?;
        Ok(replay)
    }

    pub fn claim(&self) -> usize {
        self.claim
    }

    /// The process wrote one emitted line to GOAT.
    pub fn delivered(&mut self) {
        self.queued.pop_front();
        self.report.consumed += 1;
        self.report.significant_consumed += 1;
    }

    /// GOAT's side ended with emitted lines still queued.
    pub fn undelivered(&mut self, queued: usize) {
        if queued > 0 {
            self.report.mismatches.push(format!(
                "{queued} recorded line(s) were never delivered to GOAT (a held turn end included)"
            ));
        }
    }

    pub fn write_report(&self) -> Result<(), String> {
        let mut report = self.report.clone();
        if self.may_stop && !self.stopped {
            report.significant_total -=
                self.remaining() + self.queued.iter().filter(|after| **after).count();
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

    /// Recorded entries not yet replayed (stop points left out).
    fn remaining(&self) -> usize {
        self.entries[self.cursor..]
            .iter()
            .filter(|e| !matches!(e, Entry::MayStop))
            .count()
    }

    fn fail(&mut self, detail: String) {
        if !self.stopped {
            self.stopped = true;
            self.report
                .mismatches
                .push(redact(&format!("entry {}: {detail}", self.cursor + 1)));
        }
    }

    fn pass_stop_points(&mut self) {
        while matches!(self.entries.get(self.cursor), Some(Entry::MayStop)) {
            self.may_stop = true;
            self.cursor += 1;
        }
    }

    /// Fills `"$request:<subtype>"` strings with the ids of GOAT's open control requests.
    fn fill_requests(&mut self, value: &mut Value) -> Result<(), String> {
        match value {
            Value::String(text) => {
                if let Some(subtype) = text.strip_prefix("$request:") {
                    let id = self
                        .open_requests
                        .get_mut(subtype)
                        .and_then(VecDeque::pop_front)
                        .ok_or_else(|| {
                            format!("no open GOAT control_request {subtype} to answer")
                        })?;
                    *value = id;
                }
                Ok(())
            }
            Value::Array(items) => items.iter_mut().try_for_each(|v| self.fill_requests(v)),
            Value::Object(map) => map.values_mut().try_for_each(|v| self.fill_requests(v)),
            _ => Ok(()),
        }
    }

    /// The emits from the cursor up to the next expected line.
    pub fn flush(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        while !self.stopped {
            self.pass_stop_points();
            let Some(Entry::Emit { frame }) = self.entries.get(self.cursor).cloned() else {
                break;
            };
            let mut line = frame;
            if let Err(problem) = self.fill_requests(&mut line) {
                self.fail(problem);
                break;
            }
            let ends_turn = self.dialect.ends_turn(&line);
            self.queued.push_back(self.may_stop);
            out.push(if ends_turn && !std::mem::take(&mut self.interrupted) {
                Out::HoldTurnEnd(line)
            } else {
                Out::Send(line)
            });
            self.cursor += 1;
        }
        out
    }

    /// One line from GOAT: checked against the next expected line, then the recorded answer up
    /// to the next expected line.
    pub fn handle(&mut self, message: &Value) -> Vec<Out> {
        if self.stopped {
            return Vec::new();
        }
        self.report.outbound_checked += 1;
        self.pass_stop_points();
        let problem = match self.entries.get(self.cursor) {
            Some(Entry::Expect {
                frame,
                contains,
                excludes,
            }) => {
                if !matches(frame, message) {
                    Some(format!(
                        "GOAT sent {message}, the recording expects {frame}"
                    ))
                } else {
                    text_problem(message, contains, excludes)
                        .map(|p| format!("{}: {p}", message["type"]))
                }
            }
            Some(Entry::Emit { .. }) => Some(format!("GOAT sent {message} before Claude's turn")),
            Some(Entry::MayStop) => Some(format!("GOAT sent {message} at a stop point")),
            None => Some(format!("GOAT sent {message} after the recording ended")),
        };
        if let Some(problem) = problem {
            self.fail(problem);
            return Vec::new();
        }
        if let Some(key) = self.dialect.request_key(message) {
            if self.dialect.stops_turn(&key) {
                self.interrupted = true;
            }
            let id = match self.dialect {
                Dialect::Claude => message["request_id"].clone(),
                Dialect::Pi => message["id"].clone(),
            };
            self.open_requests.entry(key).or_default().push_back(id);
        }
        self.cursor += 1;
        self.report.consumed += 1;
        self.report.significant_consumed += 1;
        self.flush()
    }

    /// GOAT closed Claude's input: a session cut short is a mismatch, unless the replay passed a
    /// `process_may_stop` point.
    pub fn closed(&mut self) {
        self.pass_stop_points();
        let queued_after_stop = self.queued.iter().filter(|after| **after).count();
        if self.may_stop && queued_after_stop > 0 {
            self.report.significant_total -= queued_after_stop;
            self.queued.clear();
        }
        if !self.stopped && self.cursor < self.entries.len() {
            if self.may_stop {
                self.report.significant_total -= self.remaining();
                self.cursor = self.entries.len();
            } else {
                self.fail("GOAT closed the process before the recording ended".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn recording(lines: &[Value]) -> Vec<u8> {
        let mut text = json!({"type": "transcript_start", "provider": "claude", "protocol": PROTOCOL, "version": "1", "scenario": "unit"}).to_string();
        for line in lines {
            text.push('\n');
            text.push_str(&line.to_string());
        }
        text.push('\n');
        text.into_bytes()
    }

    /// A scratch folder removed when dropped.
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn replay(lines: &[Value]) -> (Scratch, Replay) {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "goat2-fake-claude-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("scratch");
        let path = dir.join("t.ndjson");
        fs::write(&path, recording(lines)).expect("write");
        let replay = Replay::open(&path, &dir.join("claims")).expect("open");
        (Scratch(dir), replay)
    }

    #[test]
    fn control_responses_answer_the_request_goat_sent_and_results_wait_for_release() {
        let (_dir, mut replay) = replay(&[
            json!({"type": "expect_outbound", "frame": {"type": "control_request", "request_id": "<any>", "request": {"subtype": "initialize"}}}),
            json!({"type": "emit_inbound", "frame": {"type": "control_response", "response": {"subtype": "success", "request_id": "$request:initialize"}}}),
            json!({"type": "expect_outbound", "frame": {"type": "user", "message": "<any>"}}),
            json!({"type": "emit_inbound", "frame": {"type": "result", "subtype": "success"}}),
        ]);
        let out = replay.handle(&json!({"type": "control_request", "request_id": "req-7", "request": {"subtype": "initialize"}}));
        assert_eq!(
            out,
            vec![Out::Send(
                json!({"type": "control_response", "response": {"subtype": "success", "request_id": "req-7"}})
            )]
        );
        let out = replay.handle(&json!({"type": "user", "message": {"role": "user"}}));
        assert_eq!(
            out,
            vec![Out::HoldTurnEnd(
                json!({"type": "result", "subtype": "success"})
            )]
        );
        assert!(replay.report.mismatches.is_empty());
    }

    #[test]
    fn an_interrupted_turn_end_is_not_held_and_an_unknown_request_is_a_mismatch() {
        let (_dir, mut replay) = replay(&[
            json!({"type": "expect_outbound", "frame": {"type": "control_request", "request_id": "<any>", "request": {"subtype": "interrupt"}}}),
            json!({"type": "emit_inbound", "frame": {"type": "control_response", "response": {"subtype": "success", "request_id": "$request:interrupt"}}}),
            json!({"type": "emit_inbound", "frame": {"type": "result", "subtype": "error_during_execution"}}),
            json!({"type": "emit_inbound", "frame": {"type": "control_response", "response": {"request_id": "$request:initialize"}}}),
        ]);
        let out = replay.handle(&json!({"type": "control_request", "request_id": "r1", "request": {"subtype": "interrupt"}}));
        assert!(
            matches!(out.as_slice(), [Out::Send(_), Out::Send(result)] if result["type"] == "result")
        );
        assert!(replay.report.mismatches[0].contains("no open GOAT control_request initialize"));
    }

    #[test]
    fn a_close_after_a_stop_point_is_no_mismatch() {
        let (_dir, mut replay) = replay(&[
            json!({"type": "expect_outbound", "frame": {"type": "user", "message": "<any>"}}),
            json!({"type": "process_may_stop", "reason": "the driver may stop Claude here"}),
            json!({"type": "expect_outbound", "frame": {"type": "control_request", "request_id": "<any>", "request": {"subtype": "interrupt"}}}),
        ]);
        replay.handle(&json!({"type": "user", "message": {}}));
        replay.closed();
        assert!(replay.report.mismatches.is_empty());
        assert_eq!(
            replay.report.significant_consumed,
            replay.report.significant_total
        );
    }
}
