//! The ledger's remote work: lanes held by requests sent to another machine ([WorkLedger]).

use super::*;

impl WorkLedger {
    /// The running remote piece that request `request_id` of the bot holds.
    fn remote_index(&self, bot: &BotId, request_id: &str) -> Option<usize> {
        self.entries.iter().position(|e| {
            &e.bot_id == bot
                && e.state == WorkState::Running
                && e.remote.is_some()
                && e.request_id.as_deref() == Some(request_id)
        })
    }

    /// Whether request `request_id` already holds remote work whose worker is known: a retry of
    /// it goes to the peer again (the peer answers it from its own record) and reserves nothing.
    pub fn remote_request_bound(&self, bot: &BotId, request_id: &str) -> bool {
        self.remote_index(bot, request_id)
            .is_some_and(|i| self.entries[i].thread_id.is_some())
    }

    /// Whether request `request_id`'s remote work already reported its result here.
    pub fn remote_request_settled(&self, request_id: &str) -> bool {
        self.remote_settled.iter().any(|r| r == request_id)
    }

    /// The launch frame `correlation_id` for request `request_id` is about to leave: from here
    /// a report naming it is this work's, and the work may run on the peer whatever the call
    /// returns. Returns whether the entry changed; Err when [REMOTE_CORRELATIONS_MAX] frames of
    /// it are still unanswered (the frame must not leave).
    pub fn remote_sending(
        &mut self,
        bot: &BotId,
        request_id: &str,
        correlation_id: &str,
    ) -> Result<bool, String> {
        let Some(i) = self.remote_index(bot, request_id) else {
            return Ok(false);
        };
        let Some(r) = self.entries[i].remote.as_mut() else {
            return Ok(false);
        };
        if r.correlations.iter().any(|c| c == correlation_id) {
            return Ok(false);
        }
        if r.correlations.len() >= REMOTE_CORRELATIONS_MAX {
            return Err(format!(
                "{} launches of this work got no answer; nothing more is sent until its machine reports",
                r.correlations.len()
            ));
        }
        r.push_correlation(correlation_id);
        Ok(true)
    }

    /// The peer started request `request_id`'s work: its worker is `thread` there and its
    /// reports name `correlation_id` (on a replay the peer answers with the first frame's id).
    pub fn remote_started(
        &mut self,
        bot: &BotId,
        request_id: &str,
        correlation_id: &str,
        thread: Option<&ThreadId>,
        now_ms: i64,
    ) -> bool {
        let Some(i) = self.remote_index(bot, request_id) else {
            return false;
        };
        let e = &mut self.entries[i];
        if let Some(r) = e.remote.as_mut()
            && !r.correlations.iter().any(|c| c == correlation_id)
        {
            r.push_correlation(correlation_id);
        }
        if e.thread_id.is_none() {
            e.thread_id = thread.cloned();
        }
        e.last_progress_at_ms = e.last_progress_at_ms.max(now_ms);
        e.notes.clear();
        true
    }

    /// Request `request_id`'s remote start did not happen: its frame `sent` never left or the
    /// peer refused it. The piece leaves the ledger and its lane goes to the next queued one,
    /// unless an earlier frame of it may still have started it on the peer (outcome unknown:
    /// it waits for that frame's report or the silence bound) or, without `alone`, another call
    /// of the same request still holds it ([RemoteLaneHold]: that call settles it).
    pub fn abandon_remote(
        &mut self,
        bot: &BotId,
        request_id: &str,
        sent: Option<&str>,
        alone: bool,
        now_ms: i64,
    ) -> Option<Promotion> {
        let i = self.remote_index(bot, request_id)?;
        if self.entries[i].thread_id.is_some() {
            return None;
        }
        let r = self.entries[i].remote.as_mut()?;
        if let Some(sent) = sent {
            r.correlations.retain(|c| c != sent);
        }
        if !alone || !r.correlations.is_empty() {
            return None;
        }
        self.entries.remove(i);
        self.promote(bot, now_ms)
    }

    /// A report of remote work arrived from its peer (already checked against the correlation
    /// and the peer that holds it): a result (`terminal`) ends the work and frees its lane; any
    /// other report is a sign of life that restarts its silence clock. None: no live remote
    /// work names `correlation_id` (unknown, or settled already).
    pub fn remote_report(
        &mut self,
        correlation_id: &str,
        thread: &ThreadId,
        terminal: bool,
        now_ms: i64,
    ) -> Option<RemoteSettled> {
        let kind = if terminal {
            RemoteReport::Result
        } else {
            RemoteReport::Progress
        };
        self.remote_report_as(correlation_id, thread, kind, now_ms)
    }

    /// [Self::remote_report] with what the report said: a result settles the work, a question
    /// (`needs_input`) holds its lane on the waiting bound, progress on the silence bound.
    pub fn remote_report_as(
        &mut self,
        correlation_id: &str,
        thread: &ThreadId,
        kind: RemoteReport,
        now_ms: i64,
    ) -> Option<RemoteSettled> {
        let terminal = kind == RemoteReport::Result;
        let i = self.entries.iter().position(|e| {
            e.state == WorkState::Running
                && e.remote
                    .as_ref()
                    .is_some_and(|r| r.correlations.iter().any(|c| c == correlation_id))
        })?;
        if terminal {
            let e = self.entries.remove(i);
            if let Some(id) = e.request_id {
                self.remote_settled.push(id);
                let over = self.remote_settled.len().saturating_sub(RUN_ENDS_MAX);
                self.remote_settled.drain(..over);
            }
            return Some(RemoteSettled::Done(self.promote(&e.bot_id, now_ms)));
        }
        let e = &mut self.entries[i];
        if e.thread_id.is_none() {
            e.thread_id = Some(thread.clone());
        }
        e.last_progress_at_ms = e.last_progress_at_ms.max(now_ms);
        e.stall_alerted = false;
        // Only a result ends the wait: the peer sends no "answered" report, and progress may
        // come while the question is still open (review R2).
        if kind == RemoteReport::NeedsInput
            && let Some(r) = e.remote.as_mut()
        {
            r.waiting_on_person = true;
        }
        Some(RemoteSettled::Alive)
    }

    /// The machine a live piece of work on `thread` was sent to (None: this machine's).
    pub fn remote_host_of(&self, thread: &ThreadId) -> Option<String> {
        self.entry_for_thread(thread)
            .and_then(|e| e.remote.as_ref())
            .map(|r| r.host.clone())
    }
}
