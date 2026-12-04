//! Waiting on a thread's run by watching its log lines: `thread.wait` on a thread the caller does
//! not own only watches it (docs/lanes/MCP-T3.md section 1), so the host needs which run is awaited
//! and the reply, apart from the waiter path a parent uses for its own children.

use goat2_contracts::{LogEvent, LogLine, RunFinished, RunId, ThreadId};
use serde_json::{Value, json};

/// The awaited run: the one the caller pinned, else the active one, else the next one to start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunWatch {
    pub run: Option<RunId>,
}

impl RunWatch {
    pub fn new(run: Option<RunId>) -> Self {
        Self { run }
    }

    /// Feeds one live line and returns the awaited run's finish. With no run pinned yet, the first
    /// run that starts becomes the awaited one; a finish with no run pinned is the awaited one.
    pub fn line(&mut self, event: &LogEvent) -> Option<RunFinished> {
        match event {
            LogEvent::RunStarted(started) if self.run.is_none() => {
                self.run = Some(started.run_id.clone());
                None
            }
            LogEvent::RunFinished(f) if self.run.as_ref().is_none_or(|r| r == &f.run_id) => {
                Some(f.clone())
            }
            _ => None,
        }
    }

    /// The awaited run's finish in a thread's log, when a run is pinned and it has finished: for a
    /// finish written before the watch began or dropped by a lagging broadcast.
    pub fn in_log(&self, lines: Vec<LogLine>) -> Option<RunFinished> {
        let run = self.run.as_ref()?;
        lines.into_iter().rev().find_map(|line| match line.event {
            LogEvent::RunFinished(f) if &f.run_id == run => Some(f),
            _ => None,
        })
    }
}

/// The `thread.wait` reply for a watched thread: `Some(Some(_))` its run finished, `Some(None)` it is
/// idle, `None` the wait timed out while it still runs.
pub fn run_watch_reply(
    target: &ThreadId,
    ended: Option<Option<RunFinished>>,
    card: Option<Value>,
) -> Value {
    match ended {
        Some(Some(f)) => json!({
            "released": "completed",
            "runId": f.run_id,
            "outcome": f.outcome,
            "card": card,
        }),
        Some(None) => json!({ "released": "idle", "card": card }),
        None => json!({
            "released": "timeout",
            "waitTimedOut": true,
            "threadId": target,
            "next": "Still running: read it later with thread.read; waiting again in a loop is polling.",
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(value: Value) -> LogEvent {
        serde_json::from_value(value).expect("log event")
    }
    fn started(run: &str) -> LogEvent {
        event(json!({"type": "run.started", "runId": run, "inputIds": [], "generation": 1}))
    }
    fn finished(run: &str) -> LogEvent {
        event(json!({"type": "run.finished", "runId": run, "outcome": "completed"}))
    }

    #[test]
    fn a_pinned_watch_ignores_other_runs_and_finds_its_finish_in_the_log() {
        let mut watch = RunWatch {
            run: Some(RunId::new("r1")),
        };
        assert_eq!(watch.line(&started("r2")), None);
        assert_eq!(watch.line(&finished("r2")), None);
        assert_eq!(watch.run, Some(RunId::new("r1")));
        let done = watch.line(&finished("r1")).expect("its own finish");
        assert_eq!(done.run_id, RunId::new("r1"));
        let lines = [finished("r1"), started("r2"), finished("r2")]
            .into_iter()
            .enumerate()
            .map(|(i, e)| LogLine::new(i as u64 + 1, "2026-12-04T00:00:00Z", e))
            .collect();
        assert_eq!(
            watch.in_log(lines).map(|f| f.run_id),
            Some(RunId::new("r1"))
        );
    }

    #[test]
    fn an_unpinned_watch_takes_the_next_run_that_starts() {
        let mut watch = RunWatch::default();
        assert_eq!(watch.in_log(Vec::new()), None);
        assert_eq!(watch.line(&started("r3")), None);
        assert_eq!(watch.line(&finished("r4")), None);
        assert_eq!(
            watch.line(&finished("r3")).map(|f| f.run_id),
            Some(RunId::new("r3"))
        );
        let reply = run_watch_reply(&ThreadId::new("t"), None, None);
        assert_eq!(reply["released"], "timeout");
        assert_eq!(
            run_watch_reply(&ThreadId::new("t"), Some(None), None)["released"],
            "idle"
        );
    }
}
