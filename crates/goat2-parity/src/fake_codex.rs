//! Method-oriented replay of recorded Codex app-server traffic.
use crate::transcript::{self, Record};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
struct Exchange {
    outbound: Value,
    inbound: Vec<Value>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub consumed: usize,
    pub significant_total: usize,
    pub significant_consumed: usize,
    pub outbound_checked: usize,
    pub mismatches: Vec<String>,
    pub synthesized: Vec<String>,
    /// MCP calls made for goat_mcp_call records, with the host's answer.
    pub mcp_calls: Vec<String>,
    /// The texts of requests marked hostTextContains, as the host sent them.
    pub host_texts: Vec<String>,
}

pub struct Replay {
    exchanges: Vec<Exchange>,
    used: Vec<bool>,
    thread: String,
    claim: usize,
    dir: PathBuf,
    pub report: Report,
}

fn method(frame: &Value) -> &str {
    frame.get("method").and_then(Value::as_str).unwrap_or("")
}
fn significant(m: &str) -> bool {
    matches!(
        m,
        "thread/start" | "thread/resume" | "turn/start" | "turn/steer" | "turn/interrupt"
    )
}
/// A client reply to a server request (an approval decision, a question's answers): an id and
/// no method. Recorded replies must all be consumed, like the thread and turn requests.
fn is_reply(frame: &Value) -> bool {
    frame.get("method").is_none() && frame.get("id").is_some()
}
fn significant_exchange(frame: &Value) -> bool {
    significant(method(frame)) || is_reply(frame)
}
fn skippable(m: &str) -> bool {
    matches!(
        m,
        "config/read"
            | "thread/name/set"
            | "thread/read"
            | "account/read"
            | "account/rateLimits/read"
            | "model/list"
            | "initialized"
    )
}
fn thread_id(frame: &Value) -> Option<&str> {
    frame
        .pointer("/params/threadId")
        .or_else(|| frame.pointer("/params/thread/id"))
        .and_then(Value::as_str)
}
fn text_input(frame: &Value) -> String {
    frame
        .pointer("/params/input")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default()
}

/// How many turn/completed frames the runner allows so far: the number in the release file of
/// the fake dir, 0 when absent. Without the hold, unlimited.
pub fn allowed_completions(dir: &Path, hold: bool) -> u64 {
    if !hold {
        return u64::MAX;
    }
    fs::read_to_string(dir.join("release"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// Take one turn completion from the runner's budget. The count is shared by every fake process
/// of the run (a restarted host or another thread starts a new process), so a release spent by an
/// earlier process is not spent again (review r14). It is guarded by an OS file lock, released
/// when its process exits, and any lock or counter error is returned: the caller then emits
/// nothing and fails (review r15).
pub fn take_completion(dir: &Path, hold: bool) -> Result<bool, String> {
    if !hold {
        return Ok(true);
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("completed.lock"))
        .map_err(|e| format!("completion lock: {e}"))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5))
            }
            Err(fs::TryLockError::WouldBlock) => return Err("completion lock: timed out".into()),
            Err(fs::TryLockError::Error(e)) => return Err(format!("completion lock: {e}")),
        }
    }
    let path = dir.join("completed");
    let done: u64 = match fs::read_to_string(&path) {
        Ok(text) => text
            .trim()
            .parse()
            .map_err(|e| format!("completion count {text:?}: {e}"))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
        Err(e) => return Err(format!("completion count: {e}")),
    };
    let ok = done < allowed_completions(dir, hold);
    if ok {
        fs::write(&path, (done + 1).to_string()).map_err(|e| format!("completion count: {e}"))?;
    }
    // Dropping the file releases the lock.
    Ok(ok)
}

/// Marks a recorded request whose text the host writes: the strings it must contain.
const HOST_TEXT: &str = "__parityHostTextContains";
/// An emitted item that is an MCP call to make, not a frame to write.
pub const MCP_CALL: &str = "__parityGoatMcpCall";

type Frames = Vec<(bool, Value)>;
type Sessions = (Vec<Frames>, Vec<(usize, String)>);

/// The thread a thread/start or thread/resume at index i opens: the id in its response.
fn opened(frames: &[(bool, Value)], i: usize) -> Option<String> {
    let id = frames[i].1.get("id");
    frames[i + 1..].iter().find_map(|(o, f)| {
        (!o && f.get("method").is_none() && f.get("id") == id)
            .then(|| f.pointer("/result/thread/id").and_then(Value::as_str))
            .flatten()
            .map(str::to_owned)
    })
}

/// The recording's app-server sessions (runtime_exit-separated segments) and its claimable
/// units: each thread a session starts or resumes, in recorded order. A GOAT 2 process (one per
/// thread) claims the next one, so a host restart that resumes the thread in a new process
/// replays the recording's next session.
fn sessions(transcript: &Path) -> Result<Sessions, String> {
    let records = transcript::parse(&fs::read(transcript).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let mut segments: Vec<Frames> = vec![Vec::new()];
    for record in records {
        match record {
            Record::ExpectOutbound {
                mut frame,
                host_text_contains,
                text_contains,
                text_excludes,
                ..
            } => {
                // Read by the ACP replay only; a codex recording must not carry checks it skips.
                if text_contains.is_some() || text_excludes.is_some() {
                    return Err(
                        "textContains/textExcludes are ACP recording fields (crate::fake_acp)"
                            .into(),
                    );
                }
                if let Some(want) = host_text_contains {
                    frame[HOST_TEXT] = json!(want);
                }
                segments.last_mut().unwrap().push((true, frame))
            }
            // Emitted in place as a marker the binary turns into a real MCP call.
            Record::GoatMcpCall { name, arguments } => segments.last_mut().unwrap().push((
                false,
                json!({ MCP_CALL: {"name": name, "arguments": arguments} }),
            )),
            Record::EmitInbound { frame, .. } => segments.last_mut().unwrap().push((false, frame)),
            Record::RuntimeExit { .. } => segments.push(Vec::new()),
            Record::ProcessMayStop { .. } => {
                return Err("process_may_stop is an ACP recording record (crate::fake_acp)".into());
            }
            _ => {}
        }
    }
    let mut units = Vec::new();
    for (index, frames) in segments.iter().enumerate() {
        for (i, (outbound, frame)) in frames.iter().enumerate() {
            if *outbound && matches!(method(frame), "thread/start" | "thread/resume") {
                // A session the recording opens without a thread id in the response cannot be
                // claimed or checked, so the recording is refused (review r14).
                let thread = opened(frames, i).ok_or_else(|| {
                    format!(
                        "unsupported recording: {} in session {index} has no response naming its thread",
                        method(frame)
                    )
                })?;
                units.push((index, thread));
            }
        }
    }
    Ok((segments, units))
}

/// How many fake processes a full replay of this recording needs (one report each).
pub fn claim_count(transcript: &Path) -> Result<usize, String> {
    Ok(sessions(transcript)?.1.len())
}

/// Request fields compared besides the text: a model the recording names must be the one GOAT 2
/// asks for. Not compared: approvalPolicy (the fixtures predate v1's current full-access mapping,
/// which GOAT 2 follows: CodexTurnStartParams.ts:75-90 sends a granular policy where the
/// recordings say "never"), cwd, config overrides, client ids and collaboration settings, which
/// are GOAT 2's own.
fn param_mismatch(m: &str, recorded: &Value, live: &Value) -> Option<String> {
    let differs = |pointer: &str, what: &str| -> Option<String> {
        let want = recorded.pointer(pointer)?;
        let sent = live.pointer(pointer);
        (sent != Some(want)).then(|| {
            format!(
                "{m} {what} differs: recorded {want}, sent {}",
                sent.unwrap_or(&Value::Null)
            )
        })
    };
    // The thread a request names (resume after restart, turns, steers, interrupts) must be the
    // recorded native thread (review r14).
    if matches!(
        m,
        "thread/resume" | "turn/start" | "turn/steer" | "turn/interrupt"
    ) && let Some(mismatch) = differs("/params/threadId", "threadId")
    {
        return Some(mismatch);
    }
    if matches!(m, "thread/start" | "thread/resume" | "turn/start") {
        return differs("/params/model", "model");
    }
    None
}

impl Replay {
    pub fn open(transcript: &Path, dir: &Path) -> Result<Self, String> {
        let (mut segments, units) = sessions(transcript)?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut chosen = None;
        for (claim, unit) in units.iter().enumerate() {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dir.join(format!("claim-{claim}")))
            {
                Ok(_) => {
                    chosen = Some((claim, unit.clone()));
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        let (claim, (segment, thread)) =
            chosen.ok_or("no unclaimed thread/start or thread/resume exchange")?;
        let frames = std::mem::take(&mut segments[segment]);
        // One process per GOAT 2 thread, one v1 process for all: keep this thread's frames plus
        // frames that belong to no thread (initialize, account reads). A frame belongs to the thread
        // it names; a response to the request it answers; an unnamed notification to the request
        // it follows. Grouping after filtering keeps this thread's inbound frames that v1 received
        // while another thread's request was the latest one.
        let mut request_owner: std::collections::HashMap<String, Option<String>> =
            std::collections::HashMap::new();
        let mut current: Option<String> = None;
        let mut exchanges: Vec<Exchange> = Vec::new();
        for i in 0..frames.len() {
            let (outbound, frame) = &frames[i];
            let owner = if *outbound {
                let owner = if matches!(method(frame), "thread/start" | "thread/resume") {
                    opened(&frames, i)
                } else if is_reply(frame) {
                    // A reply belongs to the thread of the server request it answers.
                    let id = frame.get("id");
                    frames[..i]
                        .iter()
                        .rev()
                        .find(|(o, f)| !o && f.get("method").is_some() && f.get("id") == id)
                        .and_then(|(_, f)| thread_id(f))
                        .map(str::to_owned)
                } else {
                    thread_id(frame).map(str::to_owned)
                };
                if let Some(id) = frame.get("id").filter(|_| !is_reply(frame)) {
                    request_owner.insert(id.to_string(), owner.clone());
                }
                current = owner.clone();
                owner
            } else if let Some(id) = thread_id(frame) {
                Some(id.to_owned())
            } else if frame.get("method").is_none() {
                frame
                    .get("id")
                    .and_then(|id| request_owner.get(&id.to_string()).cloned())
                    .flatten()
            } else {
                current.clone()
            };
            if owner.as_ref().is_some_and(|o| o != &thread) {
                continue;
            }
            if *outbound {
                exchanges.push(Exchange {
                    outbound: frame.clone(),
                    inbound: Vec::new(),
                });
            } else if let Some(e) = exchanges.last_mut() {
                e.inbound.push(frame.clone());
            }
        }
        let used = vec![false; exchanges.len()];
        let total = exchanges
            .iter()
            .zip(&used)
            .filter(|(e, u)| !**u && significant_exchange(&e.outbound))
            .count();
        let replay = Self {
            exchanges,
            used,
            thread,
            claim,
            dir: dir.to_owned(),
            report: Report {
                significant_total: total,
                ..Report::default()
            },
        };
        replay.write_report()?;
        Ok(replay)
    }
    /// Record the outcome of an MCP call the binary made for a goat_mcp_call record.
    pub fn note_mcp_call(&mut self, outcome: Result<String, String>) -> Result<(), String> {
        match outcome {
            Ok(summary) => self.report.mcp_calls.push(summary),
            Err(e) => self
                .report
                .mismatches
                .push(format!("goat MCP call failed: {e}")),
        }
        self.write_report()
    }
    pub fn thread(&self) -> &str {
        &self.thread
    }
    fn write_report(&self) -> Result<(), String> {
        let tmp = self
            .dir
            .join(format!(".report-{}-{}.tmp", self.claim, std::process::id()));
        fs::write(
            &tmp,
            serde_json::to_vec(&self.report).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        fs::rename(tmp, self.dir.join(format!("report-{}.json", self.claim)))
            .map_err(|e| e.to_string())
    }
    fn emit(&self, index: usize, live_id: Option<&Value>, skip: bool) -> Vec<Value> {
        let e = &self.exchanges[index];
        e.inbound
            .iter()
            .filter_map(|f| {
                if thread_id(f).is_some_and(|id| id != self.thread) {
                    return None;
                }
                let response = f.get("method").is_none() && f.get("id").is_some();
                if response && (skip || f.get("id") != e.outbound.get("id")) {
                    return None;
                }
                let mut f = f.clone();
                if response {
                    if let Some(id) = live_id {
                        f["id"] = id.clone();
                    } else {
                        return None;
                    }
                }
                Some(f)
            })
            .collect()
    }
    pub fn handle(&mut self, frame: &Value) -> Result<Vec<Value>, String> {
        let m = method(frame);
        if m.is_empty() {
            return self.reply(frame);
        }
        // The GOAT 2 Codex driver's open-time account/rateLimits/read, skills/extraRoots/set and
        // thread/goal/get calls, and the thread/backgroundTerminals/list it sends each time it
        // becomes quiet (SB-04), which no v1 recording has: answered synthetically and not counted
        // against the recording's outbound frames. A recording that has the call replays it as
        // usual.
        if matches!(
            m,
            "account/rateLimits/read"
                | "skills/extraRoots/set"
                | "thread/goal/get"
                | "thread/backgroundTerminals/list"
        ) && !self.exchanges.iter().any(|e| method(&e.outbound) == m)
        {
            return self.synthesize(frame);
        }
        // Likewise its open-time route read (goat2-engine-codex `read_usage`): the one
        // config/read it sends without includeLayers.
        let route_read =
            |f: &Value| method(f) == "config/read" && f.pointer("/params/includeLayers").is_none();
        if route_read(frame) && !self.exchanges.iter().any(|e| route_read(&e.outbound)) {
            return self.synthesize(frame);
        }
        self.report.outbound_checked += 1;
        let pos = self
            .exchanges
            .iter()
            .enumerate()
            .find(|(i, e)| !self.used[*i] && method(&e.outbound) == m)
            .map(|(i, _)| i);
        let mut output = Vec::new();
        if let Some(pos) = pos {
            let blocked = (0..pos)
                .find(|i| !self.used[*i] && !skippable(method(&self.exchanges[*i].outbound)));
            if let Some(i) = blocked {
                if matches!(m, "config/read" | "account/read" | "model/list") {
                    return self.synthesize(frame);
                }
                self.report.mismatches.push(format!(
                    "out of order {m}; expected {}",
                    method(&self.exchanges[i].outbound)
                ));
                if let Some(id) = frame.get("id") {
                    output.push(json!({"id":id,"error":{"code":-32601,"message":"out of order"}}));
                }
            } else {
                for i in 0..pos {
                    if !self.used[i] {
                        output.extend(self.emit(i, None, true));
                        self.used[i] = true;
                        self.report.consumed += 1;
                    }
                }
                if matches!(m, "turn/start" | "turn/steer") {
                    let sent = text_input(frame);
                    match self.exchanges[pos].outbound.get(HOST_TEXT) {
                        Some(want) => {
                            for s in want.as_array().into_iter().flatten() {
                                let s = s.as_str().unwrap_or_default();
                                if !sent.contains(s) {
                                    self.report
                                        .mismatches
                                        .push(format!("{m} host text lacks {s:?}"));
                                }
                            }
                            self.report.host_texts.push(sent);
                        }
                        None if sent != text_input(&self.exchanges[pos].outbound) => {
                            self.report.mismatches.push(format!("{m} text differs"));
                        }
                        None => {}
                    }
                }
                if let Some(mismatch) = param_mismatch(m, &self.exchanges[pos].outbound, frame) {
                    self.report.mismatches.push(mismatch);
                }
                output.extend(self.emit(pos, frame.get("id"), false));
                self.used[pos] = true;
                self.report.consumed += 1;
                if significant(m) {
                    self.report.significant_consumed += 1;
                }
            }
        } else if matches!(m, "config/read" | "account/read" | "model/list") {
            return self.synthesize(frame);
        } else {
            self.report
                .mismatches
                .push(format!("unrecorded method {m}"));
            if let Some(id) = frame.get("id") {
                output
                    .push(json!({"id":id,"error":{"code":-32601,"message":"method not recorded"}}));
            }
        }
        self.write_report()?;
        Ok(output)
    }
    /// The host's reply to a server request the replay emitted: it must be the next recorded
    /// reply with that id, with the recorded result (or error), and then the frames recorded after
    /// it follow (the rest of an approved turn). A reply nothing recorded is a mismatch.
    fn reply(&mut self, frame: &Value) -> Result<Vec<Value>, String> {
        let Some(id) = frame.get("id") else {
            return Ok(Vec::new());
        };
        self.report.outbound_checked += 1;
        let pos = self
            .exchanges
            .iter()
            .enumerate()
            .find(|(i, e)| {
                !self.used[*i] && is_reply(&e.outbound) && e.outbound.get("id") == Some(id)
            })
            .map(|(i, _)| i);
        let Some(pos) = pos else {
            self.report
                .mismatches
                .push(format!("unrecorded reply to server request {id}"));
            self.write_report()?;
            return Ok(Vec::new());
        };
        if let Some(i) =
            (0..pos).find(|i| !self.used[*i] && !skippable(method(&self.exchanges[*i].outbound)))
        {
            self.report.mismatches.push(format!(
                "out of order reply to server request {id}; expected {}",
                method(&self.exchanges[i].outbound)
            ));
            self.write_report()?;
            return Ok(Vec::new());
        }
        for i in 0..pos {
            if !self.used[i] {
                self.used[i] = true;
                self.report.consumed += 1;
            }
        }
        let recorded = &self.exchanges[pos].outbound;
        for field in ["result", "error"] {
            if recorded.get(field) != frame.get(field) {
                self.report.mismatches.push(format!(
                    "reply to server request {id}: {field} differs: recorded {}, sent {}",
                    recorded.get(field).unwrap_or(&Value::Null),
                    frame.get(field).unwrap_or(&Value::Null)
                ));
            }
        }
        let output = self.emit(pos, None, false);
        self.used[pos] = true;
        self.report.consumed += 1;
        self.report.significant_consumed += 1;
        self.write_report()?;
        Ok(output)
    }
    fn synthesize(&mut self, frame: &Value) -> Result<Vec<Value>, String> {
        let m = method(frame);
        self.report.synthesized.push(m.into());
        let result = self
            .exchanges
            .iter()
            .rev()
            .filter(|e| method(&e.outbound) == m)
            .flat_map(|e| e.inbound.iter())
            .find_map(|f| f.get("result").cloned())
            .unwrap_or_else(|| match m {
                "config/read" => json!({"config":{},"origins":{}}),
                "model/list" => json!({"data":[],"nextCursor":null}),
                // The GOAT 2 Codex driver reads the account's limits once as a session opens
                // (goat2-engine-codex usage.rs); v1 recordings predate it: an account without
                // limits, so the driver sends nothing.
                "account/rateLimits/read" => json!({"rateLimits":{"limitId":null,"limitName":null,"primary":null,"secondary":null}}),
                // The driver reconciles the thread goal as a session opens (goat2-engine-codex);
                // v1 recordings predate it: a thread without a goal.
                "thread/goal/get" => json!({"goal":null}),
                // A recording without background terminals.
                "thread/backgroundTerminals/list" => json!({"data":[],"nextCursor":null}),
                _ => json!({}),
            });
        self.write_report()?;
        Ok(frame
            .get("id")
            .map(|id| vec![json!({"id":id,"result":result})])
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests;
