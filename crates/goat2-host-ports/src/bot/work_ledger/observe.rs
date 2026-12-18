//! What the supervisor saw: workers, runs, asks, ends, stops, and the ledger on disk ([WorkLedger]).

use super::*;

impl WorkLedger {
    /// A bot's worker the host saw running. Work the ledger reserved for this key takes it;
    /// otherwise it is tracked as new work (it still counts toward the fan-out window).
    pub fn observe_worker(
        &mut self,
        bot: &BotId,
        work_key: &str,
        thread: &ThreadId,
        target_machine: Option<String>,
        now_ms: i64,
    ) -> Observed {
        if let Some(i) = self.live_index(thread) {
            self.entries[i].state = WorkState::Running;
            return Observed::Known;
        }
        if let Some(i) = self.index_of(thread) {
            // The worker runs again. Its earlier runs that still wait for their reports keep
            // their own entries; this run gets a new one (a continuation: no fan-out count).
            // A run that ended to wait on purpose ([WorkEntry::waiting_until_ms]) is the
            // exception: its result comes from this run, which is watched in its place.
            let before = self.entries[i].clone();
            self.entries.retain(|e| {
                !(e.thread_id.as_ref() == Some(thread)
                    && e.state == WorkState::Ended
                    && e.waiting_until_ms.is_some())
            });
            let seq = self.next_seq();
            self.entries.push(WorkEntry {
                seq,
                state: WorkState::Running,
                requested_at_ms: now_ms,
                started_at_ms: Some(now_ms),
                last_progress_at_ms: now_ms,
                ended_at_ms: None,
                stall_alerted: false,
                stall_waited: false,
                silent_alerted: false,
                waiting_until_ms: None,
                asks: BTreeMap::new(),
                asks_unread: false,
                waiting_usage_limit: false,
                run: None,
                last_card_seq: 0,
                report_checked_seq: 0,
                notes: Vec::new(),
                request_id: None,
                ..before
            });
            return Observed::Known;
        }
        let key = normalize_work_key(work_key);
        // Work held for another machine is not taken by a worker seen here: its lane waits for
        // the peer's report.
        if let Some(e) = self.entries.iter_mut().find(|e| {
            &e.bot_id == bot
                && e.work_key == key
                && e.thread_id.is_none()
                && e.remote.is_none()
                && matches!(e.state, WorkState::Queued | WorkState::Running)
        }) {
            e.state = WorkState::Running;
            e.thread_id = Some(thread.clone());
            e.started_at_ms.get_or_insert(now_ms);
            e.last_progress_at_ms = now_ms;
            e.notes.clear();
            return Observed::Bound;
        }
        let stopped = self.stopped_until(bot, &key, now_ms);
        let duplicate_of = self
            .active_index(bot, &key)
            .and_then(|i| self.entries[i].thread_id.clone());
        let tripped_fanout = self.count_fanout(bot, now_ms);
        let seq = self.next_seq();
        self.entries.push(WorkEntry {
            seq,
            work_key: key,
            bot_id: bot.clone(),
            thread_id: Some(thread.clone()),
            target_machine,
            origin: WorkOrigin::Bot,
            task: String::new(),
            notes: Vec::new(),
            state: WorkState::Running,
            requested_at_ms: now_ms,
            started_at_ms: Some(now_ms),
            last_progress_at_ms: now_ms,
            ended_at_ms: None,
            stall_alerted: false,
            stall_waited: false,
            silent_alerted: false,
            waiting_until_ms: None,
            asks: BTreeMap::new(),
            asks_unread: false,
            waiting_usage_limit: false,
            run: None,
            last_card_seq: 0,
            report_checked_seq: 0,
            request_id: None,
            remote: None,
        });
        match stopped {
            Some(until_ms) => Observed::StoppedAgain { until_ms },
            None => Observed::New {
                duplicate_of,
                tripped_fanout,
            },
        }
    }

    /// The worker's current run ([WorkEntry::run]). Returns whether it changed. A new run starts
    /// its report search from scratch: the launcher lines searched for the run before may hold
    /// this run's report.
    pub fn set_run(&mut self, thread: &ThreadId, run: RunWatch) -> bool {
        let Some(i) = self.live_index(thread) else {
            return false;
        };
        let e = &mut self.entries[i];
        if e.run.as_ref() == Some(&run) {
            return false;
        }
        if e.run.as_ref().is_some_and(|r| r.run_id != run.run_id) {
            e.report_checked_seq = 0;
        }
        e.run = Some(run);
        true
    }

    /// A card version of a tracked worker: true when it is newer than the last one seen.
    pub fn note_card(&mut self, thread: &ThreadId, card_seq: u64) -> bool {
        let Some(i) = self.live_index(thread) else {
            return false;
        };
        let e = &mut self.entries[i];
        if card_seq <= e.last_card_seq {
            return false;
        }
        e.last_card_seq = card_seq;
        true
    }

    /// The supervisor saw every card up to `card_seq` at `now_ms`.
    pub fn advance_cursor(&mut self, card_seq: u64, now_ms: i64) -> bool {
        if self.card_cursor.is_some_and(|c| c >= card_seq) {
            return false;
        }
        self.card_cursor = Some(card_seq);
        self.card_cursor_at_ms = Some(now_ms);
        true
    }

    pub fn run_end_seen(&self, thread: &ThreadId, run_id: &str) -> bool {
        let key = format!("{thread}:{run_id}");
        self.ended_runs.iter().any(|k| k == &key)
    }

    pub fn remember_run_end(&mut self, thread: &ThreadId, run_id: &str) {
        if self.run_end_seen(thread, run_id) {
            return;
        }
        self.ended_runs.push(format!("{thread}:{run_id}"));
        let over = self.ended_runs.len().saturating_sub(RUN_ENDS_MAX);
        self.ended_runs.drain(..over);
    }

    /// A worker run that ended unseen (stream lag) or after another run of the same worker, and
    /// whose report is missing: its own ended entry (keyed by thread and run), so the
    /// silent-death grace applies to it until its report or its alert. `checked`: launcher log
    /// lines already searched for its report. A live entry that still names this run does not
    /// stop it: that entry moves on to the worker's next run.
    pub fn record_ended(
        &mut self,
        bot: &BotId,
        work_key: &str,
        thread: &ThreadId,
        run: RunWatch,
        ended_at_ms: i64,
        checked: u64,
    ) {
        if self.entries.iter().any(|e| {
            e.thread_id.as_ref() == Some(thread)
                && e.state == WorkState::Ended
                && e.run.as_ref().is_some_and(|r| r.run_id == run.run_id)
        }) {
            return;
        }
        let seq = self.next_seq();
        self.entries.push(WorkEntry {
            seq,
            work_key: normalize_work_key(work_key),
            bot_id: bot.clone(),
            thread_id: Some(thread.clone()),
            target_machine: None,
            origin: WorkOrigin::Bot,
            task: String::new(),
            notes: Vec::new(),
            state: WorkState::Ended,
            requested_at_ms: ended_at_ms,
            started_at_ms: run.started_at_ms,
            last_progress_at_ms: ended_at_ms,
            ended_at_ms: Some(ended_at_ms),
            stall_alerted: false,
            stall_waited: false,
            silent_alerted: false,
            waiting_until_ms: None,
            asks: BTreeMap::new(),
            asks_unread: false,
            waiting_usage_limit: false,
            run: Some(run),
            last_card_seq: 0,
            report_checked_seq: checked,
            request_id: None,
            remote: None,
        });
    }

    pub fn set_report_checked(&mut self, thread: &ThreadId, seq: u64) {
        if let Some(i) = self.index_of(thread) {
            let e = &mut self.entries[i];
            e.report_checked_seq = e.report_checked_seq.max(seq);
        }
    }

    /// An ended entry (by its seq) was checked for its report: done when `reported`, else
    /// searched up to `scanned`.
    pub fn settle_ended(&mut self, seq: u64, reported: bool, scanned: u64) {
        if reported {
            self.entries
                .retain(|e| !(e.seq == seq && e.state == WorkState::Ended));
        } else if let Some(e) = self.entries.iter_mut().find(|e| e.seq == seq) {
            e.report_checked_seq = e.report_checked_seq.max(scanned);
        }
    }

    /// The worker's ended run `run_id` (every ended run of the worker when None, and a run the
    /// ledger never knew the id of) waits on purpose until `until_ms`
    /// ([WorkEntry::waiting_until_ms]; a later time only moves it on).
    /// Returns whether anything changed.
    pub fn waiting(&mut self, thread: &ThreadId, run_id: Option<&str>, until_ms: i64) -> bool {
        let mut changed = false;
        for e in &mut self.entries {
            if e.thread_id.as_ref() != Some(thread) || e.state != WorkState::Ended {
                continue;
            }
            if run_id.is_some_and(|id| e.run.as_ref().is_some_and(|r| r.run_id != id)) {
                continue;
            }
            if e.waiting_until_ms.is_none_or(|at| at < until_ms) {
                e.waiting_until_ms = Some(until_ms);
                changed = true;
            }
        }
        changed
    }

    /// [Self::waiting] for the ended entry `seq`.
    pub fn mark_waiting(&mut self, seq: u64, until_ms: i64) -> bool {
        let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| e.seq == seq && e.state == WorkState::Ended)
        else {
            return false;
        };
        if e.waiting_until_ms.is_some_and(|at| at >= until_ms) {
            return false;
        }
        e.waiting_until_ms = Some(until_ms);
        true
    }

    /// The ended entry `seq` already waits on purpose: it waits until `until_ms` (never earlier
    /// than before). An entry that does not wait is left alone.
    pub fn extend_waiting(&mut self, seq: u64, until_ms: i64) -> bool {
        let marked = self
            .entries
            .iter()
            .any(|e| e.seq == seq && e.waiting_until_ms.is_some());
        marked && self.mark_waiting(seq, until_ms)
    }

    /// A run of the worker started at `started_at_ms`: its ended runs that ended to wait
    /// ([WorkEntry::waiting_until_ms]) and started before it are superseded (their result is a
    /// later run's) and leave the ledger. Returns whether any did.
    pub fn supersede_waiting(&mut self, thread: &ThreadId, started_at_ms: i64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| {
            !(e.thread_id.as_ref() == Some(thread)
                && e.state == WorkState::Ended
                && e.waiting_until_ms.is_some()
                && e.run
                    .as_ref()
                    .and_then(|r| r.started_at_ms)
                    .is_some_and(|s| s < started_at_ms))
        });
        self.entries.len() != before
    }

    /// The worker made progress: resets its stall clock and its stall alert.
    pub fn progress(&mut self, thread: &ThreadId, now_ms: i64) -> bool {
        let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| e.thread_id.as_ref() == Some(thread) && e.state == WorkState::Running)
        else {
            return false;
        };
        e.last_progress_at_ms = e.last_progress_at_ms.max(now_ms);
        e.stall_alerted = false;
        e.stall_waited = false;
        true
    }

    /// The person waits on the stalled run `run_id` of `thread` (`work_stall_wait`). False when
    /// no running entry of that thread is on that run.
    pub fn stall_wait(&mut self, thread: &ThreadId, run_id: &str) -> bool {
        let Some(e) = self.entries.iter_mut().find(|e| {
            e.thread_id.as_ref() == Some(thread)
                && e.state == WorkState::Running
                && e.run.as_ref().is_some_and(|r| r.run_id == run_id)
        }) else {
            return false;
        };
        if e.stall_alerted {
            e.stall_waited = true;
        }
        true
    }

    /// Set the worker's open asks to `open`: new ones start their clock at `now_ms`, closed
    /// ones are dropped. Returns whether anything changed.
    ///
    /// The stall clock stands still while any ask is open ([crate::bot::watchdog::scan]): the worker
    /// waits on a person, however long they take (Akeru's SilenceWatchdog). A closed ask is the
    /// person's answer, so it restarts the clock at `now_ms`: a worker answered after 20
    /// minutes is not reported stalled the moment it resumes.
    pub fn sync_asks(&mut self, thread: &ThreadId, open: &[String], now_ms: i64) -> bool {
        let Some(i) = self.live_index(thread) else {
            return false;
        };
        let e = &mut self.entries[i];
        let was_unread = std::mem::take(&mut e.asks_unread);
        let before = e.asks.len();
        e.asks.retain(|id, _| open.contains(id));
        // Asks that could not be read and are now gone were answered while unread.
        let answered = e.asks.len() != before || (was_unread && open.is_empty());
        if answered {
            e.last_progress_at_ms = e.last_progress_at_ms.max(now_ms);
            e.stall_alerted = false;
            e.stall_waited = false;
        }
        let mut changed = answered || was_unread;
        for id in open {
            if !e.asks.contains_key(id) {
                e.asks.insert(
                    id.clone(),
                    AskWatch {
                        opened_at_ms: now_ms,
                        alerted: false,
                    },
                );
                changed = true;
            }
        }
        changed
    }

    /// Mark whether the live worker entry is paused waiting for a usage-limit reset. Leaving the
    /// wait resets the stall clock so resumed work is not immediately flagged as stalled.
    pub fn set_waiting_usage_limit(
        &mut self,
        thread: &ThreadId,
        waiting: bool,
        now_ms: i64,
    ) -> bool {
        let Some(i) = self.live_index(thread) else {
            return false;
        };
        let e = &mut self.entries[i];
        if e.waiting_usage_limit == waiting {
            return false;
        }
        e.waiting_usage_limit = waiting;
        e.last_progress_at_ms = e.last_progress_at_ms.max(now_ms);
        e.stall_alerted = false;
        e.stall_waited = false;
        true
    }

    /// The worker's card shows open asks its fold could not give: hold its stall clock until a
    /// read settles them ([Self::sync_asks]). Returns whether anything changed.
    pub fn asks_unread(&mut self, thread: &ThreadId) -> bool {
        let Some(i) = self.live_index(thread) else {
            return false;
        };
        !std::mem::replace(&mut self.entries[i].asks_unread, true)
    }

    /// The worker's run ended. `reported` = its result reached the bot: the work is done and
    /// leaves the ledger. Otherwise it waits for the report ([Self::reported]) until the
    /// watchdog's silent-death grace runs out. Either way its lane is free.
    pub fn ended(&mut self, thread: &ThreadId, reported: bool, now_ms: i64) -> Option<Promotion> {
        let i = self.live_index(thread)?;
        let bot = self.entries[i].bot_id.clone();
        let held_lane = self.entries[i].state == WorkState::Running;
        if reported {
            self.entries.remove(i);
        } else {
            let e = &mut self.entries[i];
            e.state = WorkState::Ended;
            e.ended_at_ms.get_or_insert(now_ms);
            e.asks.clear();
            e.asks_unread = false;
            e.waiting_usage_limit = false;
        }
        if held_lane {
            self.promote(&bot, now_ms)
        } else {
            None
        }
    }

    /// The report of the worker's run `run_id` (None: a run the ledger never knew the id of)
    /// reached the bot: that run's ended entry is done; other runs still wait for theirs.
    pub fn reported(&mut self, thread: &ThreadId, run_id: Option<&str>) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| {
            !(e.thread_id.as_ref() == Some(thread)
                && e.state == WorkState::Ended
                && e.run.as_ref().map(|r| r.run_id.as_str()) == run_id)
        });
        self.entries.len() != before
    }

    /// The worker's thread is gone (deleted).
    pub fn removed(&mut self, thread: &ThreadId, now_ms: i64) -> Option<Promotion> {
        self.ended(thread, false, now_ms)
    }

    /// The worker's work can never go on (#5893): its thread was archived, or its workspace
    /// preparation failed for good (nothing reached the agent and no Retry is offered). Its live
    /// entry leaves the ledger: its lane goes to the next queued piece and a new request for its
    /// key starts afresh instead of joining it (JOINED_NOTE). An earlier run of it that ended and
    /// still waits for its report keeps its own entry and its silent-death watch.
    pub fn dismissed(&mut self, thread: &ThreadId, now_ms: i64) -> Option<Promotion> {
        self.ended(thread, true, now_ms)
    }

    /// The local workers of `bot`'s queued or running work on `work_key`: the ones a new
    /// request for that key would join, checked with [Self::dismissed] first.
    pub fn live_workers(&self, bot: &BotId, work_key: &str) -> Vec<ThreadId> {
        let key = normalize_work_key(work_key);
        self.entries
            .iter()
            .filter(|e| {
                &e.bot_id == bot
                    && e.work_key == key
                    && e.remote.is_none()
                    && matches!(e.state, WorkState::Queued | WorkState::Running)
            })
            .filter_map(|e| e.thread_id.clone())
            .collect()
    }

    /// The person stopped work: its key is blocked for `config.stop_cooldown_ms`. With
    /// `thread`, only that worker's queued or running entry leaves the ledger (another worker
    /// on the same key stays tracked, and an earlier run of this worker that ended and still
    /// waits for its report keeps waiting: its silent-death watch is not the stopped run's);
    /// without, every piece of the key does. Each lane freed goes to the next queued piece.
    pub fn stop_by_person(
        &mut self,
        bot: &BotId,
        work_key: &str,
        thread: Option<&ThreadId>,
        now_ms: i64,
    ) -> Vec<Promotion> {
        let key = normalize_work_key(work_key);
        self.block(bot, &key, now_ms);
        let before = self.running(bot);
        self.entries.retain(|e| match thread {
            Some(t) => e.thread_id.as_ref() != Some(t) || e.state == WorkState::Ended,
            None => !(&e.bot_id == bot && e.work_key == key),
        });
        let freed = before.saturating_sub(self.running(bot));
        (0..freed)
            .map_while(|_| self.promote(bot, now_ms))
            .collect()
    }

    /// The person resumed work they stopped: the key is no longer blocked.
    pub fn resume(&mut self, bot: &BotId, work_key: &str) -> bool {
        let key = normalize_work_key(work_key);
        let before = self.stops.len();
        self.stops
            .retain(|s| !(&s.bot_id == bot && s.work_key == key));
        self.stops.len() != before
    }

    /// [Self::resume] at `now_ms`, remembered for the stop cooldown: a stop the host's store
    /// shows on a worker of the key from before now no longer blocks it
    /// ([super::super::dispatch_safety]). Returns whether a stop record was lifted.
    pub fn resume_at(&mut self, bot: &BotId, work_key: &str, now_ms: i64) -> bool {
        let key = normalize_work_key(work_key);
        self.resumes
            .retain(|r| !(&r.bot_id == bot && r.work_key == key));
        self.resumes.push(ResumeRecord {
            bot_id: bot.clone(),
            work_key: key.clone(),
            resumed_at_ms: now_ms,
        });
        self.resume(bot, &key)
    }

    /// When the person last resumed `work_key` of `bot` ([Self::resume_at]).
    pub fn resumed_at(&self, bot: &BotId, work_key: &str) -> Option<i64> {
        let key = normalize_work_key(work_key);
        self.resumes
            .iter()
            .filter(|r| &r.bot_id == bot && r.work_key == key)
            .map(|r| r.resumed_at_ms)
            .max()
    }

    /// The person stopped work at `now_ms`: its key is blocked for `config.stop_cooldown_ms`
    /// (STOPPED_AGAIN), and nothing else changes: a worker that went on with a later run keeps
    /// its lane ([crate::bot::watchdog]). Returns until when.
    pub fn block(&mut self, bot: &BotId, work_key: &str, now_ms: i64) -> i64 {
        let key = normalize_work_key(work_key);
        let until_ms = now_ms + self.config.stop_cooldown_ms;
        self.stops
            .retain(|s| !(&s.bot_id == bot && s.work_key == key));
        self.stops.push(StopRecord {
            bot_id: bot.clone(),
            work_key: key,
            stopped_at_ms: now_ms,
            until_ms,
        });
        until_ms
    }

    /// Drop stop records that ran out.
    pub fn prune(&mut self, now_ms: i64) {
        self.stops.retain(|s| s.until_ms > now_ms);
        // A resume matters only against a stop that can still be in force.
        let horizon = now_ms.saturating_sub(self.config.stop_cooldown_ms);
        self.resumes.retain(|r| r.resumed_at_ms > horizon);
    }

    /// Read the ledger; a missing file is an empty ledger.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err),
        }
    }

    /// Write the ledger whole (a unique temp file, then rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
        std::fs::write(&tmp, bytes)
            .and_then(|()| std::fs::rename(&tmp, path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp);
            })
    }
}
