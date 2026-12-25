//! SB-04: Codex background terminals keep the process (v1 codexThreadStatuses.ts `terminalsRunning`).
//!
//! A command Codex runs on a PTY (unified exec) can outlive its turn: a dev server, a watcher. It is a
//! child of the app-server and dies with it, so the driver must not count as quiet while one runs:
//! neither the host's idle reclaim nor the driver's own idle exit may stop the process. Codex lists
//! them per thread (`thread/backgroundTerminals/list`). Each time the driver becomes otherwise quiet
//! it asks for its own thread and every native subagent thread it has seen (v1 asks the root and its
//! descendants, CodexAdapterV2.ts:6480-6497; a command's `processId` is often unknown, so it is not the
//! trigger), and again every [RECHECK] while one still runs. The list counts as out from the moment it
//! is due, so the busy flag the host reads never shows a quiet gap. This module only decides; the
//! actor sends and applies.

use std::collections::BTreeSet;
use std::time::Duration;

use tokio::time::Instant;

use serde_json::Value;

use crate::protocol::METHOD_NOT_FOUND;
use crate::transport::CallError;

/// How often a thread with a running background terminal is asked again (the default of
/// [crate::engine::CodexEngineOptions::terminal_recheck]).
pub const RECHECK: Duration = Duration::from_secs(15);
/// The longest one list may take (an optional read: no answer never retires the connection); no
/// answer counts as running.
pub(super) const PROBE_LIMIT: Duration = Duration::from_secs(10);
/// Native subagent threads remembered (the subagent registry's own cap, src/subagents.rs).
const MAX_THREADS: usize = 256;
/// JSON-RPC invalid request: Codex's answer for a thread it no longer has loaded.
const INVALID_REQUEST: i64 = -32600;

/// What one thread's list said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Terminals {
    Running,
    None,
    /// Codex no longer has the thread: unloading it ended its terminals (v1 CodexExitedCommandItems.ts:32-34).
    Gone,
}

/// v1's rule (codexThreadStatuses.ts terminalsRunning): only an older Codex without the method, an
/// empty page or an unloaded thread (v1 CodexExitedCommandItems.ts: unloading ended its terminals)
/// means none. Any other answer (an error, no answer, a page GOAT cannot read) counts as running,
/// so nothing is stopped on a guess. An empty page means none whatever its cursor, as in v1, so a
/// cursor that never ends cannot hold the process forever.
pub(super) fn terminals(result: &Result<Value, CallError>) -> Terminals {
    match result {
        Ok(page) => {
            if page
                .get("data")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
            {
                Terminals::None
            } else {
                Terminals::Running
            }
        }
        Err(CallError::Rpc(error)) if error.code == METHOD_NOT_FOUND => Terminals::None,
        Err(CallError::Rpc(error))
            if error.code == INVALID_REQUEST
                && error
                    .message
                    .to_ascii_lowercase()
                    .starts_with("thread not found") =>
        {
            Terminals::Gone
        }
        Err(_) => Terminals::Running,
    }
}

#[derive(Debug, Default)]
pub(super) struct TerminalWatch {
    /// Native subagent threads seen in this process (the driver's own thread is always asked).
    threads: BTreeSet<String>,
    /// Threads whose last list had a terminal running.
    running: BTreeSet<String>,
    /// The generation of the list out, if one is.
    in_flight: Option<u64>,
    /// Threads forgotten since that list went out: its answers for them count for nothing.
    forgotten: BTreeSet<String>,
    generation: u64,
    /// Asked since the driver was last busy.
    checked: bool,
    recheck_at: Option<Instant>,
    recheck: Duration,
}

impl TerminalWatch {
    /// A running terminal is asked again every `recheck`. A `fresh` process has run no command
    /// yet, so nothing is asked until its first turn ends.
    pub(super) fn new(recheck: Duration, fresh: bool) -> Self {
        Self {
            checked: fresh,
            recheck,
            ..Self::default()
        }
    }

    /// A native subagent thread of this process.
    pub(super) fn note_thread(&mut self, thread: &str) {
        if self.threads.len() < MAX_THREADS && self.threads.insert(thread.to_string()) {
            // A thread first seen while quiet is asked at once.
            self.note_activity();
        }
    }

    /// Stops watching an archived or closed child thread for background terminals.
    pub(super) fn forget_thread(&mut self, thread: &str) {
        self.threads.remove(thread);
        self.running.remove(thread);
        if self.in_flight.is_some() {
            self.forgotten.insert(thread.to_string());
        }
        if self.running.is_empty() {
            self.recheck_at = None;
        }
    }

    /// A turn or one of its items moved (in any thread of this process). It may have started a
    /// terminal, and a list sent before it may be stale: ask again once quiet. Called for every
    /// such notification, also those handled in a batch with no quiet check between them.
    pub(super) fn note_activity(&mut self) {
        self.checked = false;
        self.in_flight = None;
        self.recheck_at = None;
    }

    /// The threads to ask now (with the generation the answer must carry). A busy driver is asked
    /// again once it is quiet; a quiet one only when a running terminal is due a re-check.
    pub(super) fn due(
        &mut self,
        quiet: bool,
        own: &str,
        now: Instant,
    ) -> Option<(u64, Vec<String>)> {
        if !quiet {
            self.note_activity();
            return None;
        }
        if self.in_flight.is_some() || (self.checked && self.recheck_at.is_none_or(|at| now < at)) {
            return None;
        }
        self.generation += 1;
        self.in_flight = Some(self.generation);
        self.forgotten.clear();
        self.checked = true;
        self.recheck_at = None;
        let mut threads = vec![own.to_string()];
        threads.extend(self.threads.iter().filter(|t| *t != own).cloned());
        Some((self.generation, threads))
    }

    /// The answer for each thread asked. An answer to an older list changes nothing.
    pub(super) fn answered(
        &mut self,
        generation: u64,
        answers: &[(String, Terminals)],
        now: Instant,
    ) {
        if self.in_flight != Some(generation) {
            return;
        }
        self.in_flight = None;
        for (thread, answer) in answers {
            if self.forgotten.contains(thread) {
                continue;
            }
            match answer {
                Terminals::Running => {
                    self.running.insert(thread.clone());
                }
                Terminals::None => {
                    self.running.remove(thread);
                }
                Terminals::Gone => {
                    self.running.remove(thread);
                    self.threads.remove(thread);
                }
            }
        }
        self.recheck_at = (!self.running.is_empty()).then(|| now + self.recheck);
    }

    /// A list is out or a thread still runs a background terminal: the driver is not quiet.
    pub(super) fn holds(&self) -> bool {
        self.in_flight.is_some() || !self.running.is_empty()
    }

    /// When to ask again.
    pub(super) fn deadline(&self) -> Option<Instant> {
        (self.checked && self.in_flight.is_none())
            .then_some(self.recheck_at)
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::RpcError;
    use serde_json::json;

    #[cfg(unix)]
    fn thread_cpu_time() -> Duration {
        let mut time = std::mem::MaybeUninit::<libc::timespec>::uninit();
        // SAFETY: clock_gettime initializes the supplied timespec on success.
        let result =
            unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, time.as_mut_ptr()) };
        assert_eq!(result, 0);
        let time = unsafe { time.assume_init() };
        Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    }

    #[cfg(not(unix))]
    fn thread_cpu_time() -> Duration {
        Duration::ZERO
    }

    fn page(data: Value, cursor: Value) -> Result<Value, CallError> {
        Ok(json!({ "data": data, "nextCursor": cursor }))
    }

    fn rpc(code: i64, message: &str) -> Result<Value, CallError> {
        Err(CallError::Rpc(RpcError {
            code,
            message: message.into(),
            data: None,
        }))
    }

    #[test]
    fn only_a_complete_empty_page_an_older_codex_or_an_unloaded_thread_means_no_terminal() {
        assert_eq!(terminals(&page(json!([]), Value::Null)), Terminals::None);
        assert_eq!(terminals(&Ok(json!({ "data": [] }))), Terminals::None);
        assert_eq!(
            terminals(&rpc(METHOD_NOT_FOUND, "Method not found")),
            Terminals::None
        );
        assert_eq!(
            terminals(&rpc(-32600, "thread not found: thr-1")),
            Terminals::Gone
        );
        let dev = json!([{ "command": "pnpm dev", "cwd": "/w", "itemId": "i", "processId": "p" }]);
        assert_eq!(terminals(&page(dev, Value::Null)), Terminals::Running);
        assert_eq!(
            terminals(&page(json!([]), json!("more"))),
            Terminals::None,
            "an empty page is none whatever its cursor (v1)"
        );
        assert_eq!(terminals(&Ok(json!({}))), Terminals::Running);
        assert_eq!(
            terminals(&rpc(-32600, "invalid params")),
            Terminals::Running
        );
        assert_eq!(
            terminals(&rpc(-32600, "bad request: thread not found in cache")),
            Terminals::Running,
            "only Codex's own thread-not-found answer drops a thread"
        );
        assert_eq!(terminals(&rpc(-32603, "internal")), Terminals::Running);
        assert_eq!(
            terminals(&Err(CallError::Deadline {
                method: "thread/backgroundTerminals/list".into()
            })),
            Terminals::Running
        );
        assert_eq!(terminals(&Err(CallError::Closed)), Terminals::Running);
    }

    #[test]
    fn every_quiet_edge_asks_and_holds_the_driver_until_the_answer() {
        let now = Instant::now();
        assert_eq!(
            TerminalWatch::new(RECHECK, true).due(true, "own", now),
            None,
            "a new process is not asked"
        );
        let mut watch = TerminalWatch::new(RECHECK, false);
        assert!(!watch.holds());
        assert_eq!(watch.due(false, "own", now), None, "busy: nothing asked");
        let (generation, threads) = watch
            .due(true, "own", now)
            .expect("asked on the quiet edge");
        assert_eq!(threads, vec!["own".to_string()]);
        assert!(watch.holds(), "held from the moment the list is due");
        assert_eq!(watch.due(true, "own", now), None, "one list at a time");
        watch.answered(generation, &[("own".into(), Terminals::None)], now);
        assert!(!watch.holds());
        assert_eq!(
            watch.due(true, "own", now + RECHECK * 4),
            None,
            "quiet: not asked again"
        );
        // The next turn ends: asked again.
        assert_eq!(watch.due(false, "own", now), None);
        assert!(watch.due(true, "own", now).is_some());
    }

    #[test]
    fn a_running_terminal_holds_the_driver_until_a_later_list_is_empty() {
        let now = Instant::now();
        let mut watch = TerminalWatch::new(RECHECK, false);
        let (generation, _) = watch.due(true, "own", now).unwrap();
        watch.answered(generation, &[("own".into(), Terminals::Running)], now);
        assert!(watch.holds());
        assert_eq!(watch.deadline(), Some(now + RECHECK));
        assert_eq!(watch.due(true, "own", now + RECHECK / 2), None);
        let (again, _) = watch.due(true, "own", now + RECHECK).expect("asked again");
        assert!(watch.holds());
        watch.answered(again, &[("own".into(), Terminals::None)], now + RECHECK);
        assert!(!watch.holds());
        assert_eq!(watch.deadline(), None);
    }

    #[test]
    fn busy_activity_clears_a_recheck_deadline_before_the_next_turn() {
        let now = Instant::now();
        let mut watch = TerminalWatch::new(RECHECK, false);
        let (generation, _) = watch.due(true, "own", now).unwrap();
        watch.answered(generation, &[("own".into(), Terminals::Running)], now);
        assert_eq!(watch.deadline(), Some(now + RECHECK));

        assert_eq!(watch.due(false, "own", now + RECHECK), None);
        assert_eq!(watch.deadline(), None);
        assert!(watch.due(true, "own", now + RECHECK).is_some());
    }

    #[test]
    fn subagent_threads_are_asked_too_and_an_unloaded_one_is_forgotten() {
        let now = Instant::now();
        let mut watch = TerminalWatch::new(RECHECK, false);
        watch.note_thread("sub-a");
        watch.note_thread("sub-b");
        watch.note_thread("sub-a");
        let (generation, threads) = watch.due(true, "own", now).unwrap();
        assert_eq!(
            threads,
            vec!["own".to_string(), "sub-a".into(), "sub-b".into()]
        );
        watch.answered(
            generation,
            &[
                ("own".into(), Terminals::None),
                ("sub-a".into(), Terminals::Gone),
                ("sub-b".into(), Terminals::Running),
            ],
            now,
        );
        assert!(watch.holds());
        let (generation, threads) = watch.due(true, "own", now + RECHECK).unwrap();
        assert_eq!(threads, vec!["own".to_string(), "sub-b".into()]);
        watch.answered(
            generation,
            &[
                ("own".into(), Terminals::None),
                ("sub-b".into(), Terminals::None),
            ],
            now + RECHECK,
        );
        assert!(!watch.holds());
    }

    /// A child archived while a list is out: its late "running" answer put it back among the
    /// running threads, and as no later list asks about it the driver stayed busy and asked again
    /// every [RECHECK] forever.
    #[test]
    fn a_thread_forgotten_while_the_list_is_out_is_not_held_by_its_late_answer() {
        let now = Instant::now();
        let mut watch = TerminalWatch::new(RECHECK, true);
        watch.note_thread("child");
        let (generation, threads) = watch.due(true, "own", now).expect("asked");
        assert_eq!(threads, vec!["own".to_string(), "child".into()]);
        watch.forget_thread("child");
        watch.answered(
            generation,
            &[
                ("own".into(), Terminals::None),
                ("child".into(), Terminals::Running),
            ],
            now,
        );
        assert!(!watch.holds(), "the forgotten child no longer counts");
        let mut asked = 0;
        for step in 1..=20 {
            asked += usize::from(watch.due(true, "own", now + RECHECK * step).is_some());
        }
        assert_eq!(asked, 0, "an idle driver asks nothing");
        // Seen again (unarchived), it counts again.
        watch.note_thread("child");
        let (generation, _) = watch.due(true, "own", now).expect("asked again");
        watch.answered(generation, &[("child".into(), Terminals::Running)], now);
        assert!(watch.holds());
    }

    #[test]
    fn a_turn_while_the_list_is_out_asks_again_once_quiet_and_a_late_answer_changes_nothing() {
        let now = Instant::now();
        let mut watch = TerminalWatch::new(RECHECK, false);
        let (stale, _) = watch.due(true, "own", now).unwrap();
        assert_eq!(watch.due(false, "own", now), None);
        watch.answered(stale, &[("own".into(), Terminals::None)], now);
        assert_eq!(watch.deadline(), None, "the stale answer was dropped");
        let (fresh, _) = watch
            .due(true, "own", now)
            .expect("asked again after the turn");
        assert_ne!(fresh, stale);
        watch.answered(stale, &[("own".into(), Terminals::None)], now);
        assert!(watch.holds(), "the fresh list is still out");
    }

    #[test]
    fn turn_activity_handled_in_a_batch_still_asks_once_quiet() {
        // C-Gate P1: a turn that starts and ends inside one batch of queued events is never seen
        // busy by the loop; its notifications alone must make the next quiet check ask.
        let now = Instant::now();
        let mut watch = TerminalWatch::new(RECHECK, true);
        assert_eq!(watch.due(true, "own", now), None);
        watch.note_activity();
        let (generation, _) = watch.due(true, "own", now).expect("asked after the batch");
        watch.answered(generation, &[("own".into(), Terminals::Running)], now);
        assert!(watch.holds());
        // Activity while a list is out drops that list: its answer may predate a new terminal.
        let (out, _) = watch.due(true, "own", now + RECHECK).unwrap();
        watch.note_activity();
        watch.answered(out, &[("own".into(), Terminals::None)], now + RECHECK);
        assert!(
            watch.holds(),
            "the dropped answer did not clear the running terminal"
        );
        assert!(watch.due(true, "own", now + RECHECK).is_some());
    }

    #[test]
    fn a_subagent_thread_first_seen_while_quiet_is_asked_at_once() {
        let now = Instant::now();
        let mut watch = TerminalWatch::new(RECHECK, true);
        watch.note_thread("sub-a");
        let (_, threads) = watch
            .due(true, "own", now)
            .expect("asked for the new thread");
        assert_eq!(threads, vec!["own".to_string(), "sub-a".into()]);
    }

    #[test]
    fn terminal_watch_cpu_spin_harness_reports_timer_poll_count_and_thread_cpu() {
        let now = Instant::now();
        let mut watch = TerminalWatch::new(RECHECK, false);
        let (generation, _) = watch.due(true, "own", now).unwrap();
        watch.answered(generation, &[("own".into(), Terminals::Running)], now);
        assert_eq!(watch.due(false, "own", now + RECHECK), None);

        let check_at = now + RECHECK * 2;
        let started = thread_cpu_time();
        let mut polls = 0;
        for _ in 0..1_000_000 {
            if watch
                .deadline()
                .is_some_and(|deadline| deadline <= check_at)
            {
                polls += 1;
            } else {
                break;
            }
        }
        let cpu = thread_cpu_time() - started;
        println!(
            "terminal_watch_harness polls={polls} thread_cpu_us={}",
            cpu.as_micros()
        );
    }
}
