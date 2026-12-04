//! Git `GIT_TRACE2_EVENT` monitor for live hook start/finish detection during commit & push.
//!
//! Ported from GOAT 1 `apps/server/src/vcs/gitTrace2Monitor.ts:45-212` @ `9a305e95e5b`.
//! All trace2 reads and event deliveries are serialized under one `Mutex<Trace2State>` (matching
//! v1's `deltaMutex` semaphore) with an explicit `finished` flag so background polling,
//! synchronous stream flushes, and finalization can never reorder events or emit after completion.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::{GitActionProgressEvent, GitActionProgressStream};
use serde_json::Value;
use tempfile::TempPath;
use tokio::task::JoinHandle;

use super::progress::{self, GitActionProgressSink};
use crate::worktree::git::{Git, GitCommandError, GitOptions, GitOutput};

const TRACE2_POLL_INTERVAL: Duration = Duration::from_millis(40);

struct ActiveHook {
    hook_name: String,
    started_at: Instant,
}

struct Trace2State {
    offset: u64,
    remainder: Vec<u8>,
    active_hooks: HashMap<String, ActiveHook>,
    hook_stack: Vec<String>,
    finished: bool,
}

/// Watches a scoped `GIT_TRACE2_EVENT` JSONL file and emits `hook_started` / `hook_finished`.
pub(super) struct Trace2HookMonitor {
    _temp_path: TempPath,
    path_buf: PathBuf,
    state: Arc<Mutex<Trace2State>>,
    sink: GitActionProgressSink,
    poll_task: JoinHandle<()>,
}

impl Trace2HookMonitor {
    pub(super) fn start(sink: GitActionProgressSink) -> Option<Self> {
        let file = tempfile::Builder::new()
            .prefix("goat-git-trace2-")
            .suffix(".json")
            .tempfile()
            .ok()?;
        // Release the handle immediately (required on Windows so git can append freely) while
        // `TempPath` keeps cleanup-on-drop semantics.
        let temp_path = file.into_temp_path();
        let path_buf = temp_path.to_path_buf();
        let state = Arc::new(Mutex::new(Trace2State {
            offset: 0,
            remainder: Vec::new(),
            active_hooks: HashMap::new(),
            hook_stack: Vec::new(),
            finished: false,
        }));

        let poll_path = path_buf.clone();
        let poll_state = Arc::clone(&state);
        let poll_sink = Arc::clone(&sink);
        let poll_task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(TRACE2_POLL_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let Ok(mut guard) = poll_state.lock() else {
                    break;
                };
                if guard.finished {
                    break;
                }
                read_delta_locked(&poll_path, &mut guard, &poll_sink);
            }
        });

        Some(Self {
            _temp_path: temp_path,
            path_buf,
            state,
            sink,
            poll_task,
        })
    }

    pub(super) fn env_pair(&self) -> (String, String) {
        (
            "GIT_TRACE2_EVENT".to_owned(),
            self.path_buf.to_string_lossy().into_owned(),
        )
    }

    /// Atomically drains newly appended trace2 lines and emits one `HookOutput` line under the
    /// same serialized state lock, so `hook_started` always precedes output and never races
    /// background polling or `finish()`.
    pub(super) fn emit_output_line(&self, stream: GitActionProgressStream, text: String) {
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        if guard.finished {
            return;
        }
        read_delta_locked(&self.path_buf, &mut guard, &self.sink);
        let hook_name = guard.hook_stack.last().cloned();
        (self.sink)(GitActionProgressEvent::HookOutput {
            hook_name,
            stream,
            text,
        });
    }

    /// Stops polling, flushes remaining lines (including any trailing line without `\n`), closes
    /// any hooks that exited without a `child_exit` record (v1 `GitManager.ts:1921-1929`), and
    /// marks the monitor finished so no further event can ever be emitted.
    pub(super) fn finish(self, command_succeeded: bool) {
        self.poll_task.abort();
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        if guard.finished {
            return;
        }
        read_delta_locked(&self.path_buf, &mut guard, &self.sink);
        let trailing = std::mem::take(&mut guard.remainder);
        let trailing_str = String::from_utf8_lossy(&trailing);
        let trimmed = trailing_str.trim();
        if !trimmed.is_empty() {
            let mut events = Vec::new();
            handle_trace_line(trimmed, &mut guard, &mut events);
            for event in events {
                (self.sink)(event);
            }
        }
        let remaining: Vec<ActiveHook> = guard.active_hooks.drain().map(|(_, v)| v).collect();
        guard.hook_stack.clear();
        for hook in remaining {
            let duration_ms = u32::try_from(hook.started_at.elapsed().as_millis()).ok();
            (self.sink)(GitActionProgressEvent::HookFinished {
                hook_name: hook.hook_name,
                exit_code: if command_succeeded { Some(0) } else { None },
                duration_ms,
            });
        }
        guard.finished = true;
    }
}

impl Drop for Trace2HookMonitor {
    fn drop(&mut self) {
        self.poll_task.abort();
        if let Ok(mut guard) = self.state.lock() {
            guard.finished = true;
        }
    }
}

/// Runs `git` with live `GIT_TRACE2_EVENT` hook tracking whenever an
/// [`progress::ACTIVE_GIT_ACTION_PROGRESS`] sink is scoped on the current task.
///
/// When `stream_output` is true (local commit/checkout hooks), redacted stdout/stderr lines are
/// also streamed as `HookOutput`. When false (e.g., `git push`), only trace2 hook start/finish
/// events are emitted so remote server text and remote URLs are never forwarded.
pub(super) async fn run_git_with_hook_progress<S: AsRef<str>>(
    git: &Git,
    operation: &'static str,
    cwd: &Path,
    args: &[S],
    mut opts: GitOptions<'_>,
    stream_output: bool,
) -> Result<GitOutput, GitCommandError> {
    let Some(sink) = progress::active_sink() else {
        return git.run(operation, cwd, args, opts).await;
    };

    let monitor = Trace2HookMonitor::start(Arc::clone(&sink));
    if let Some(m) = &monitor {
        opts.env.push(m.env_pair());
    }

    let monitor_ref = monitor.as_ref();
    let stream_sink = |is_stderr: bool, raw_line: &str| {
        let Some(text) = progress::sanitize_progress_text(raw_line) else {
            return;
        };
        let stream = if is_stderr {
            GitActionProgressStream::Stderr
        } else {
            GitActionProgressStream::Stdout
        };
        if let Some(m) = monitor_ref {
            m.emit_output_line(stream, text);
        } else {
            sink(GitActionProgressEvent::HookOutput {
                hook_name: None,
                stream,
                text,
            });
        }
    };
    if stream_output {
        opts.on_stream_line = Some(&stream_sink);
    }

    let result = git.run(operation, cwd, args, opts).await;
    let succeeded = result.as_ref().is_ok_and(GitOutput::success);
    if let Some(m) = monitor {
        m.finish(succeeded);
    }
    result
}

fn read_delta_locked(path: &Path, guard: &mut Trace2State, sink: &GitActionProgressSink) {
    if guard.finished {
        return;
    }
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return,
    };
    if file.seek(SeekFrom::Start(guard.offset)).is_err() {
        return;
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() || bytes.is_empty() {
        return;
    }
    guard.offset = guard.offset.saturating_add(bytes.len() as u64);
    let mut combined = std::mem::take(&mut guard.remainder);
    combined.extend_from_slice(&bytes);
    let mut events = Vec::new();
    let mut start = 0usize;
    while let Some(rel_nl) = combined[start..].iter().position(|&b| b == b'\n') {
        let end = start + rel_nl;
        let decoded = String::from_utf8_lossy(&combined[start..end]);
        let line = decoded.trim_end_matches('\r').trim();
        if !line.is_empty() {
            handle_trace_line(line, guard, &mut events);
        }
        start = end + 1;
    }
    guard.remainder = combined[start..].to_vec();
    for event in events {
        sink(event);
    }
}

/// Port of v1 `trace2ChildKey` (`gitTrace2Monitor.ts:46-53`).
fn trace2_child_key(record: &serde_json::Map<String, Value>) -> Option<String> {
    if let Some(child_id) = record.get("child_id") {
        let id_str = match child_id {
            Value::Number(n) => Some(n.to_string()),
            Value::String(s) => Some(s.clone()),
            _ => None,
        };
        if let Some(id) = id_str {
            if let Some(sid) = record.get("sid").and_then(Value::as_str) {
                return Some(format!("{sid}\n{id}"));
            }
            return Some(id);
        }
    }
    record
        .get("hook_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn handle_trace_line(line: &str, state: &mut Trace2State, out: &mut Vec<GitActionProgressEvent>) {
    let Ok(Value::Object(record)) = serde_json::from_str::<Value>(line) else {
        return;
    };
    let Some(event_kind) = record.get("event").and_then(Value::as_str) else {
        return;
    };
    let Some(child_key) = trace2_child_key(&record) else {
        return;
    };
    let hook_from_event = record
        .get("hook_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if event_kind == "child_start" {
        if record.get("child_class").and_then(Value::as_str) != Some("hook") {
            return;
        }
        let Some(hook_name) = hook_from_event else {
            return;
        };
        let hook_name = hook_name.to_owned();
        state.active_hooks.insert(
            child_key,
            ActiveHook {
                hook_name: hook_name.clone(),
                started_at: Instant::now(),
            },
        );
        state.hook_stack.push(hook_name.clone());
        out.push(GitActionProgressEvent::HookStarted { hook_name });
        return;
    }

    if event_kind == "child_exit"
        && let Some(started) = state.active_hooks.remove(&child_key)
    {
        if let Some(pos) = state
            .hook_stack
            .iter()
            .rposition(|name| name == &started.hook_name)
        {
            state.hook_stack.remove(pos);
        }
        let exit_code = record
            .get("code")
            .and_then(Value::as_i64)
            .and_then(|c| i32::try_from(c).ok());
        let duration_ms = u32::try_from(started.started_at.elapsed().as_millis()).ok();
        out.push(GitActionProgressEvent::HookFinished {
            hook_name: started.hook_name,
            exit_code,
            duration_ms,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_child_start_and_exit_for_nested_sessions() {
        let mut state = Trace2State {
            offset: 0,
            remainder: Vec::new(),
            active_hooks: HashMap::new(),
            hook_stack: Vec::new(),
            finished: false,
        };
        let mut events = Vec::new();
        // Non-hook child is ignored.
        handle_trace_line(
            r#"{"event":"child_start","sid":"s1","child_id":0,"child_class":"transport/https"}"#,
            &mut state,
            &mut events,
        );
        assert!(events.is_empty());

        handle_trace_line(
            r#"{"event":"child_start","sid":"s1","child_id":1,"child_class":"hook","hook_name":"pre-commit"}"#,
            &mut state,
            &mut events,
        );
        assert_eq!(state.hook_stack, vec!["pre-commit"]);
        // Nested git process reuses child_id 1 with a different sid.
        handle_trace_line(
            r#"{"event":"child_start","sid":"s1/s2","child_id":1,"child_class":"hook","hook_name":"prepare-commit-msg"}"#,
            &mut state,
            &mut events,
        );
        assert_eq!(state.hook_stack, vec!["pre-commit", "prepare-commit-msg"]);
        handle_trace_line(
            r#"{"event":"child_exit","sid":"s1/s2","child_id":1,"code":0}"#,
            &mut state,
            &mut events,
        );
        assert_eq!(state.hook_stack, vec!["pre-commit"]);
        handle_trace_line(
            r#"{"event":"child_exit","sid":"s1","child_id":1,"code":1}"#,
            &mut state,
            &mut events,
        );
        assert!(state.hook_stack.is_empty());
        assert_eq!(events.len(), 4);
        assert!(matches!(
            &events[0],
            GitActionProgressEvent::HookStarted { hook_name } if hook_name == "pre-commit"
        ));
        assert!(matches!(
            &events[3],
            GitActionProgressEvent::HookFinished { hook_name, exit_code: Some(1), .. } if hook_name == "pre-commit"
        ));
    }

    #[tokio::test]
    async fn finished_monitor_ignores_late_writes_and_output() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&events);
        let sink: GitActionProgressSink = Arc::new(move |ev| {
            captured.lock().expect("lock").push(ev);
        });
        let monitor = Trace2HookMonitor::start(Arc::clone(&sink)).expect("start monitor");
        let path = monitor.path_buf.clone();
        let state = Arc::clone(&monitor.state);
        monitor.finish(true);
        // Any late trace2 write or late poll sees `finished == true` and emits nothing.
        let _ = std::fs::write(
            &path,
            "{\"event\":\"child_start\",\"sid\":\"s1\",\"child_id\":1,\"child_class\":\"hook\",\"hook_name\":\"late\"}\n",
        );
        if let Ok(mut guard) = state.lock() {
            read_delta_locked(&path, &mut guard, &sink);
        }
        assert!(events.lock().expect("lock").is_empty());
    }
}
