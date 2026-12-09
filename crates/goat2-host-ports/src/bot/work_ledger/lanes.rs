//! The ledger's local lanes: limits, requests, binding, abandoning and promotion ([WorkLedger]).

use super::*;

impl WorkLedger {
    pub fn new(config: WorkConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    /// The bot's lane limit (at least 1).
    pub fn lanes_for(&self, bot: &BotId) -> u32 {
        self.max_lanes
            .get(bot)
            .copied()
            .unwrap_or(self.config.max_lanes)
            .max(1)
    }

    /// Set a bot's lane limit; 0 returns it to the default.
    pub fn set_max_lanes(&mut self, bot: &BotId, lanes: u32) {
        if lanes == 0 {
            self.max_lanes.remove(bot);
        } else {
            self.max_lanes.insert(bot.clone(), lanes);
        }
    }

    /// Pieces of work holding one of the bot's lanes.
    pub fn running(&self, bot: &BotId) -> usize {
        self.entries
            .iter()
            .filter(|e| &e.bot_id == bot && e.state == WorkState::Running)
            .count()
    }

    /// The bot's queue, first in first.
    pub fn queued(&self, bot: &BotId) -> Vec<&WorkEntry> {
        let mut q: Vec<&WorkEntry> = self
            .entries
            .iter()
            .filter(|e| &e.bot_id == bot && e.state == WorkState::Queued)
            .collect();
        q.sort_by_key(|e| e.seq);
        q
    }

    pub fn entry_for_thread(&self, thread: &ThreadId) -> Option<&WorkEntry> {
        self.index_of(thread).map(|i| &self.entries[i])
    }

    /// The thread's queued or running entry (at most one per thread).
    pub(super) fn live_index(&self, thread: &ThreadId) -> Option<usize> {
        self.entries.iter().position(|e| {
            e.thread_id.as_ref() == Some(thread)
                && matches!(e.state, WorkState::Queued | WorkState::Running)
        })
    }

    /// The thread's live entry, else its newest ended one. A worker can hold several ended
    /// entries, one per run that still waits for its report ([Self::record_ended]).
    pub(super) fn index_of(&self, thread: &ThreadId) -> Option<usize> {
        self.live_index(thread).or_else(|| {
            self.entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.thread_id.as_ref() == Some(thread))
                .max_by_key(|(_, e)| e.seq)
                .map(|(i, _)| i)
        })
    }

    /// Whether the thread has a queued or running entry.
    pub fn has_live(&self, thread: &ThreadId) -> bool {
        self.live_index(thread).is_some()
    }

    /// A run of the worker started at `started_at_ms`: every earlier run of it that still
    /// waits for its report is bounded there ([RunWatch::until_ms]).
    pub fn bound_older_runs(&mut self, thread: &ThreadId, started_at_ms: i64) {
        for e in &mut self.entries {
            if e.thread_id.as_ref() != Some(thread) || e.state != WorkState::Ended {
                continue;
            }
            if let Some(run) = &mut e.run
                && run.until_ms.is_none()
                && run.started_at_ms.is_none_or(|s| s < started_at_ms)
            {
                run.until_ms = Some(started_at_ms);
            }
        }
    }

    /// Until when the person's stop blocks this key (None = not blocked at `now_ms`).
    pub fn stopped_until(&self, bot: &BotId, work_key: &str, now_ms: i64) -> Option<i64> {
        let key = normalize_work_key(work_key);
        self.stops
            .iter()
            .filter(|s| &s.bot_id == bot && s.work_key == key && s.until_ms > now_ms)
            .map(|s| s.until_ms)
            .max()
    }

    pub(super) fn active_index(&self, bot: &BotId, key: &str) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                &e.bot_id == bot
                    && e.work_key == key
                    && matches!(e.state, WorkState::Queued | WorkState::Running)
            })
            .min_by_key(|(_, e)| e.seq)
            .map(|(i, _)| i)
    }

    pub(super) fn next_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    /// The bot's fan-out state with expired pauses and old timestamps dropped.
    pub(super) fn fanout_now(&mut self, bot: &BotId, now_ms: i64) -> &mut FanoutState {
        let window = self.config.fanout_window_ms;
        let f = self.fanout.entry(bot.clone()).or_default();
        if f.paused_until_ms.is_some_and(|until| until <= now_ms) {
            *f = FanoutState::default();
        }
        f.recent.retain(|at| now_ms - at < window);
        f
    }

    /// Count one new piece of work toward the bot's fan-out window. Returns true when this one
    /// tripped the pause.
    pub(super) fn count_fanout(&mut self, bot: &BotId, now_ms: i64) -> bool {
        let limit = self.config.fanout_limit as usize;
        let pause = self.config.fanout_pause_ms;
        let f = self.fanout_now(bot, now_ms);
        f.recent.push(now_ms);
        if f.paused_until_ms.is_none() && f.recent.len() > limit {
            f.paused_until_ms = Some(now_ms + pause);
            f.tripped_at_count = u32::try_from(f.recent.len()).unwrap_or(u32::MAX);
            f.alerted = false;
            return true;
        }
        false
    }

    /// Decide a delegation request at `now_ms`.
    pub fn request(&mut self, req: WorkRequest, now_ms: i64) -> Admission {
        self.request_with(req, now_ms, |_| false)
    }

    /// [Self::request], where `in_flight(request_id)` says that a call of this process still
    /// holds that request's remote start ([RemoteLaneHold]): such a start is never presumed lost.
    pub fn request_with(
        &mut self,
        req: WorkRequest,
        now_ms: i64,
        in_flight: impl Fn(&str) -> bool,
    ) -> Admission {
        let key = normalize_work_key(&req.work_key);
        let bot = req.bot_id.clone();
        if let Some(again) = self.retried(&req) {
            return again;
        }
        let claim = req
            .request_id
            .clone()
            .unwrap_or_else(|| crate::util::new_id("req"));
        let remote = req.remote.then(|| RemoteWatch {
            host: req.target_machine.clone().unwrap_or_default(),
            correlations: Vec::new(),
            waiting_on_person: false,
        });
        if req.resume && req.origin == WorkOrigin::Person {
            self.stops
                .retain(|s| !(s.bot_id == bot && s.work_key == key));
        } else if let Some(until_ms) = self.stopped_until(&bot, &key, now_ms) {
            return Admission::StoppedAgain { until_ms };
        }
        if let Some(i) = self.active_index(&bot, &key) {
            let stall_ms = self.config.stall_ms;
            let e = &mut self.entries[i];
            // A lane is held for this work and no start is under way: a promoted piece no call
            // claimed yet, or a start that has not produced its worker within the stall window
            // (its outcome unknown so far, presumed lost). This request starts it.
            let unstarted = e.state == WorkState::Running && e.thread_id.is_none();
            // A remote start whose frame may have left (its outcome unknown), or that a call
            // here still holds, is not lost: its peer's report or the silence bound settles it.
            let remote_pending = e.remote.as_ref().is_some_and(|r| {
                !r.correlations.is_empty() || e.request_id.as_deref().is_some_and(&in_flight)
            });
            let lost = !remote_pending && e.started_at_ms.is_some_and(|at| now_ms - at >= stall_ms);
            if unstarted && (e.request_id.is_none() || lost) {
                e.request_id = Some(claim);
                e.started_at_ms = Some(now_ms);
                e.last_progress_at_ms = now_ms;
                e.stall_alerted = false;
                e.stall_waited = false;
                // This call starts it, here or on the machine it names: a frame an earlier
                // (lost) start sent is not this one's.
                if req.remote {
                    e.target_machine = req.target_machine.clone();
                }
                e.remote = remote;
                return Admission::Start { work_key: key };
            }
            let existing_thread_id = e.thread_id.clone();
            if existing_thread_id.is_none() && !req.task.trim().is_empty() {
                e.notes.push(cap(&req.task, NOTE_MAX_CHARS));
                let over = e.notes.len().saturating_sub(NOTES_MAX);
                e.notes.drain(..over);
            }
            return Admission::JoinedNote { existing_thread_id };
        }
        let limit = self.config.fanout_limit as usize;
        let pause = self.config.fanout_pause_ms;
        if req.origin != WorkOrigin::Person {
            let f = self.fanout_now(&bot, now_ms);
            if let Some(until_ms) = f.paused_until_ms {
                return Admission::FanoutPaused { until_ms };
            }
            if f.recent.len() >= limit {
                let until_ms = now_ms + pause;
                f.paused_until_ms = Some(until_ms);
                f.tripped_at_count = u32::try_from(f.recent.len() + 1).unwrap_or(u32::MAX);
                f.alerted = false;
                return Admission::FanoutPaused { until_ms };
            }
        }
        self.count_fanout(&bot, now_ms);
        let running = self.running(&bot);
        let lanes = self.lanes_for(&bot) as usize;
        let seq = self.next_seq();
        let start = running < lanes;
        self.entries.push(WorkEntry {
            seq,
            work_key: key.clone(),
            bot_id: bot.clone(),
            thread_id: None,
            target_machine: req.target_machine,
            origin: req.origin,
            task: cap(&req.task, TASK_MAX_CHARS),
            notes: Vec::new(),
            state: if start {
                WorkState::Running
            } else {
                WorkState::Queued
            },
            requested_at_ms: now_ms,
            started_at_ms: start.then_some(now_ms),
            last_progress_at_ms: now_ms,
            ended_at_ms: None,
            stall_alerted: false,
            stall_waited: false,
            silent_alerted: false,
            asks: BTreeMap::new(),
            asks_unread: false,
            waiting_usage_limit: false,
            run: None,
            last_card_seq: 0,
            report_checked_seq: 0,
            request_id: Some(claim),
            remote,
        });
        if start {
            Admission::Start { work_key: key }
        } else {
            Admission::Queued {
                position: self.queued(&bot).len(),
            }
        }
    }

    /// What a retry of a live request (same [WorkRequest::request_id], same bot) gets: the
    /// decision it got before (its worker's thread once it has one). None: not a retry.
    pub(super) fn retried(&self, req: &WorkRequest) -> Option<Admission> {
        let id = req.request_id.as_deref()?;
        let e = self.entries.iter().find(|e| {
            e.bot_id == req.bot_id
                && e.request_id.as_deref() == Some(id)
                && matches!(e.state, WorkState::Queued | WorkState::Running)
        })?;
        Some(match (e.state, &e.thread_id) {
            (WorkState::Queued, _) => Admission::Queued {
                position: self
                    .queued(&e.bot_id)
                    .iter()
                    .position(|q| q.seq == e.seq)
                    .map_or(1, |p| p + 1),
            },
            (_, None) => Admission::Start {
                work_key: e.work_key.clone(),
            },
            (_, Some(thread)) => Admission::JoinedNote {
                existing_thread_id: Some(thread.clone()),
            },
        })
    }

    /// The worker for a started (or promoted) piece of work exists now.
    pub fn bind(&mut self, bot: &BotId, work_key: &str, thread: &ThreadId, now_ms: i64) -> bool {
        let key = normalize_work_key(work_key);
        let Some(e) = self.entries.iter_mut().find(|e| {
            &e.bot_id == bot
                && e.work_key == key
                && e.state == WorkState::Running
                && e.thread_id.is_none()
                && e.remote.is_none()
        }) else {
            return false;
        };
        e.thread_id = Some(thread.clone());
        e.last_progress_at_ms = now_ms;
        e.notes.clear();
        true
    }

    /// The worker of the start that request `request_id` holds exists now.
    pub fn bind_request(
        &mut self,
        bot: &BotId,
        request_id: &str,
        thread: &ThreadId,
        now_ms: i64,
    ) -> bool {
        let Some(e) = self.entries.iter_mut().find(|e| {
            &e.bot_id == bot
                && e.state == WorkState::Running
                && e.thread_id.is_none()
                && e.request_id.as_deref() == Some(request_id)
        }) else {
            return false;
        };
        e.thread_id = Some(thread.clone());
        e.last_progress_at_ms = now_ms;
        e.notes.clear();
        true
    }

    /// The start that request `request_id` holds did not happen (nothing was made): the
    /// piece leaves the ledger and its lane goes to the next queued one. A start another
    /// request took over, or one whose worker exists, is left alone.
    pub fn abandon_request(
        &mut self,
        bot: &BotId,
        request_id: &str,
        now_ms: i64,
    ) -> Option<Promotion> {
        let i = self.entries.iter().position(|e| {
            &e.bot_id == bot
                && e.state == WorkState::Running
                && e.thread_id.is_none()
                && e.request_id.as_deref() == Some(request_id)
        })?;
        self.entries.remove(i);
        self.promote(bot, now_ms)
    }

    /// A started piece of work could not start after all: free its lane.
    pub fn abandon(&mut self, bot: &BotId, work_key: &str, now_ms: i64) -> Option<Promotion> {
        let key = normalize_work_key(work_key);
        let i = self.entries.iter().position(|e| {
            &e.bot_id == bot
                && e.work_key == key
                && e.state == WorkState::Running
                && e.thread_id.is_none()
        })?;
        self.entries.remove(i);
        self.promote(bot, now_ms)
    }

    /// Give the oldest queued piece of the bot a lane, if one is free. One per call.
    pub fn promote(&mut self, bot: &BotId, now_ms: i64) -> Option<Promotion> {
        if self.running(bot) >= self.lanes_for(bot) as usize {
            return None;
        }
        let i = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| &e.bot_id == bot && e.state == WorkState::Queued)
            .min_by_key(|(_, e)| e.seq)
            .map(|(i, _)| i)?;
        let e = &mut self.entries[i];
        e.state = WorkState::Running;
        e.started_at_ms = Some(now_ms);
        e.last_progress_at_ms = now_ms;
        // Any call may start it now ([Self::request]).
        e.request_id = None;
        Some(Promotion {
            seq: e.seq,
            bot_id: e.bot_id.clone(),
            work_key: e.work_key.clone(),
            task: e.task.clone(),
            notes: e.notes.clone(),
            target_machine: e.target_machine.clone(),
        })
    }
}
