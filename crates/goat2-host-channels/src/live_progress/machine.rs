//! Decides what one conversation's progress does next. Pure: the driver asks [Machine::next], does it, and reports
//! the outcome with [Machine::done], so two writes of one message never overlap.

use std::time::Duration;

use tokio::time::Instant;

use super::status::Status;
use super::transport::{Cadence, LiveHandle, Outcome};

/// How long a run may take to start after the person's message.
const START_GRACE: Duration = Duration::from_secs(15);
const TYPING_MAX: Duration = Duration::from_secs(10 * 60);
/// Fast phase changes settle for this long before an edit.
const SETTLE: Duration = Duration::from_millis(700);
/// After a run ends, how long its answer may take to reach the thread log.
const ANSWER_GRACE: Duration = Duration::from_secs(5);
/// How long a queued answer may take to be delivered before the message says so.
const REPLY_MAX: Duration = Duration::from_secs(10 * 60);
/// A wait longer than this ends progress writes for the run.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
const HOP_RETRY: Duration = Duration::from_secs(5);
/// A Stop that never reports back does not freeze the message.
const HOLD_MAX: Duration = Duration::from_secs(30);
const MAX_FAILURES: u32 = 3;
const MAX_HOP_FAILURES: u32 = 12;
const MAX_CLOSE_ATTEMPTS: u32 = 5;

/// Where the durable outbox is with the answers written since the person's message.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ReplyState {
    #[default]
    None,
    Pending,
    Delivered,
    /// Given up, or it may not have arrived.
    Unconfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    Typing,
    /// Show this status text beside the conversation.
    Status(String),
    ClearStatus,
    Post(String),
    Edit(String),
    /// Write this last text and leave the message.
    Close(String),
    /// Delete the message.
    Retire,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    Do(Action),
    WaitUntil(Instant),
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Following,
    /// The run ended; the message waits for the answer's delivery.
    Ending(Instant),
    /// A person pressed Stop and the host has not answered yet.
    Held(Instant),
    Closing(String),
    Retiring,
    Finished,
}

#[derive(Debug)]
pub(crate) struct Machine {
    cadence: Cadence,
    started: Instant,
    state: State,
    busy: bool,
    seen_busy: bool,
    waiting: bool,
    reply: ReplyState,
    /// Log position of the run's answer.
    answer: Option<u64>,
    /// How far the outbox has read the thread log.
    read: u64,
    unconfirmed_text: String,

    next_typing: Option<Instant>,
    /// In place of typing, where the platform shows a status text.
    status: Option<Status>,

    text: String,
    shown: Option<String>,
    changed: Option<Instant>,
    handle: Option<LiveHandle>,
    last_write: Instant,
    not_before: Instant,
    edit_every: Duration,
    posting: bool,
    editing: bool,
    replaced: bool,
    failures: u32,
    hop_failures: u32,
    close_attempts: u32,
}

impl Machine {
    pub(crate) fn new(cadence: Cadence, unconfirmed_text: String, now: Instant) -> Self {
        Self {
            cadence,
            started: now,
            state: State::Following,
            busy: false,
            seen_busy: false,
            waiting: false,
            reply: ReplyState::None,
            answer: None,
            read: 0,
            unconfirmed_text,
            next_typing: Some(now),
            status: None,
            text: String::new(),
            shown: None,
            changed: None,
            handle: None,
            last_write: now,
            not_before: now,
            edit_every: cadence.edit,
            posting: true,
            editing: true,
            replaced: false,
            failures: 0,
            hop_failures: 0,
            close_attempts: 0,
        }
    }

    /// The platform shows a status text: it takes the place of typing.
    pub(crate) fn with_status(mut self, now: Instant) -> Self {
        self.status = Some(Status::new(now));
        self.next_typing = None;
        self
    }

    pub(crate) fn handle(&self) -> Option<&LiveHandle> {
        self.handle.as_ref()
    }

    pub(crate) fn following(&self) -> bool {
        self.state == State::Following
    }

    /// The bot works on it, as far as the message tells: Stop has something to act on.
    pub(crate) fn working(&self) -> bool {
        matches!(self.state, State::Following | State::Held(_))
    }

    pub(crate) fn ending(&self) -> bool {
        matches!(self.state, State::Ending(_))
    }

    pub(crate) fn seen_busy(&self) -> bool {
        self.seen_busy
    }

    /// The text the message should show, and whether the run waits for a person.
    pub(crate) fn set_text(&mut self, text: String, waiting: bool, now: Instant) {
        self.waiting = waiting;
        if let Some(status) = &mut self.status {
            status.set_text(&text);
        }
        if self.shown.as_deref() == Some(text.as_str()) {
            self.changed = None;
        } else if self.changed.is_none() {
            self.changed = Some(now);
        }
        self.text = text;
    }

    /// The plan has several steps: the message need not wait behind the status text.
    pub(crate) fn set_planned(&mut self, planned: bool) {
        if let Some(status) = &mut self.status {
            status.set_planned(planned);
        }
    }

    /// Whether the thread has an active run or queued input.
    pub(crate) fn set_busy(&mut self, busy: bool, now: Instant) {
        self.busy = busy;
        self.seen_busy |= busy;
        match self.state {
            State::Following if !busy && (self.seen_busy || self.reply != ReplyState::None) => {
                self.state = State::Ending(now);
            }
            // A follow-up run started before the message left.
            State::Ending(_) if busy => {
                self.state = State::Following;
                self.answer = None;
            }
            _ => {}
        }
    }

    pub(crate) fn set_reply(&mut self, reply: ReplyState) {
        self.reply = reply;
    }

    pub(crate) fn answered(&mut self, seq: u64) {
        self.answer = Some(seq);
    }

    pub(crate) fn forget_answer(&mut self) {
        self.answer = None;
    }

    pub(crate) fn outbox_read(&mut self, seq: u64) {
        self.read = self.read.max(seq);
    }

    /// Stop was pressed: nothing is written until the host answered.
    pub(crate) fn hold(&mut self, now: Instant) {
        if self.following() || self.ending() {
            self.state = State::Held(now);
        }
    }

    /// The host refused the Stop: go on.
    pub(crate) fn release(&mut self) {
        if matches!(self.state, State::Held(_)) {
            self.state = State::Following;
        }
    }

    pub(crate) fn close(&mut self, text: String) {
        if !matches!(self.state, State::Retiring | State::Finished) {
            self.state = State::Closing(text);
        }
    }

    /// A newer message of the person took over: this message goes away now.
    pub(crate) fn supersede(&mut self) {
        if !matches!(self.state, State::Closing(_) | State::Finished) {
            self.state = State::Retiring;
        }
    }

    pub(crate) fn next(&mut self, now: Instant) -> Step {
        let step = self.step(now);
        // The bot no longer works on it: the status goes first, and the last one to go ends the task.
        let clear = self.status.as_ref().filter(|_| !self.working());
        match (clear.and_then(Status::clear_due), step) {
            (Some(at), _) if at <= now => Step::Do(Action::ClearStatus),
            (Some(at), Step::Finished) => Step::WaitUntil(at),
            (Some(at), Step::WaitUntil(other)) => Step::WaitUntil(at.min(other)),
            (_, step) => step,
        }
    }

    fn step(&mut self, now: Instant) -> Step {
        match self.state.clone() {
            State::Finished => Step::Finished,
            State::Held(since) if now >= since + HOLD_MAX => {
                self.release();
                self.step(now)
            }
            State::Held(since) => Step::WaitUntil(since + HOLD_MAX),
            State::Closing(text) => self.last_write_step(Action::Close(text), now),
            State::Retiring => self.last_write_step(Action::Retire, now),
            State::Ending(since) => self.ending_step(since, now),
            State::Following => self.following_step(now),
        }
    }

    fn last_write_step(&mut self, action: Action, now: Instant) -> Step {
        if self.handle.is_none() || self.close_attempts >= MAX_CLOSE_ATTEMPTS {
            self.state = State::Finished;
            return Step::Finished;
        }
        if now < self.not_before {
            return Step::WaitUntil(self.not_before);
        }
        Step::Do(action)
    }

    fn ending_step(&mut self, since: Instant, now: Instant) -> Step {
        if self.handle.is_none() {
            self.state = State::Finished;
            return Step::Finished;
        }
        let queued = self.answer.is_some_and(|seq| self.read >= seq);
        if !queued && now < since + ANSWER_GRACE {
            return Step::WaitUntil(since + ANSWER_GRACE);
        }
        self.state = match self.reply {
            ReplyState::Pending if now < since + REPLY_MAX => {
                return Step::WaitUntil(since + REPLY_MAX);
            }
            ReplyState::Pending | ReplyState::Unconfirmed => {
                State::Closing(self.unconfirmed_text.clone())
            }
            ReplyState::None | ReplyState::Delivered => State::Retiring,
        };
        self.not_before = now;
        self.step(now)
    }

    fn following_step(&mut self, now: Instant) -> Step {
        if !self.seen_busy && now >= self.started + START_GRACE {
            self.state = State::Finished;
            return Step::Finished;
        }
        let mut due = Vec::with_capacity(4);
        let mut first_message = self.cadence.first_message;
        if let Some(status) = &self.status {
            first_message = status.message_after(first_message);
            due.extend(status.due().map(|(at, text)| (at, Action::Status(text))));
        }
        if let Some(at) = self.typing_due(now) {
            due.push((at, Action::Typing));
        }
        if self.handle.is_none() {
            if self.posting && self.busy {
                let at = (self.started + first_message).max(self.not_before);
                due.push((at, Action::Post(self.text.clone())));
            }
        } else if self.editing
            && let Some(changed) = self.changed
        {
            let at = (self.last_write + self.edit_every)
                .max(changed + SETTLE)
                .max(self.not_before);
            due.push((at, Action::Edit(self.text.clone())));
        }
        if !self.seen_busy {
            due.push((self.started + START_GRACE, Action::Typing));
        }
        match due.into_iter().min_by_key(|(at, _)| *at) {
            Some((at, action)) if at <= now => Step::Do(action),
            Some((at, _)) => Step::WaitUntil(at),
            None => Step::WaitUntil(now + TYPING_MAX),
        }
    }

    fn typing_due(&self, now: Instant) -> Option<Instant> {
        let wanted = !self.waiting
            && now < self.started + TYPING_MAX
            && (self.handle.is_none() || self.cadence.typing_with_message);
        self.next_typing.filter(|_| wanted)
    }

    pub(crate) fn done(
        &mut self,
        action: &Action,
        outcome: Outcome<Option<LiveHandle>>,
        now: Instant,
    ) {
        match action {
            Action::Typing => self.typing_done(&outcome, now),
            Action::Status(text) => {
                if let Some(status) = &mut self.status {
                    status.wrote(text, &outcome, now);
                }
            }
            Action::ClearStatus => {
                if let Some(status) = &mut self.status {
                    status.cleared(&outcome, now);
                }
            }
            Action::Post(text) => self.posted(text, outcome, now),
            Action::Edit(text) => self.edited(text, &outcome, now),
            Action::Close(_) | Action::Retire => match outcome {
                Outcome::RetryAfter(_) | Outcome::HopUnavailable | Outcome::Ambiguous => {
                    self.close_attempts += 1;
                    let wait = match outcome {
                        Outcome::RetryAfter(asked) => asked.min(LONGEST_WAIT),
                        _ => HOP_RETRY,
                    };
                    self.not_before = now + wait;
                }
                _ => self.state = State::Finished,
            },
        }
    }

    /// A typing failure ends typing at most: the message and its Stop button stay.
    fn typing_done(&mut self, outcome: &Outcome<Option<LiveHandle>>, now: Instant) {
        self.next_typing = match outcome {
            Outcome::Refused | Outcome::Gone => None,
            Outcome::RetryAfter(asked) => Some(now + (*asked).max(self.cadence.typing)),
            _ => Some(now + self.cadence.typing),
        };
    }

    fn posted(&mut self, text: &str, outcome: Outcome<Option<LiveHandle>>, now: Instant) {
        match outcome {
            Outcome::Done(Some(handle)) => {
                self.handle = Some(handle);
                self.wrote(text, now);
                if let Some(status) = &mut self.status {
                    status.message_written();
                }
            }
            Outcome::RetryAfter(asked) => self.posting = self.retry(asked, now),
            Outcome::HopUnavailable => self.posting = self.hop_retry(now),
            // Refused, or it may have landed under an id nobody knows: never a second one.
            _ => self.posting = false,
        }
    }

    fn edited(&mut self, text: &str, outcome: &Outcome<Option<LiveHandle>>, now: Instant) {
        match outcome {
            Outcome::Done(_) => self.wrote(text, now),
            Outcome::RetryAfter(asked) => {
                self.editing = self.retry(*asked, now);
                if self.failures >= 2 {
                    self.edit_every = self.edit_every.saturating_mul(2).min(LONGEST_WAIT);
                }
            }
            Outcome::Ambiguous => self.editing = self.retry(self.edit_every, now),
            Outcome::HopUnavailable => self.editing = self.hop_retry(now),
            Outcome::Gone => {
                self.handle = None;
                self.shown = None;
                self.posting = !std::mem::replace(&mut self.replaced, true);
            }
            Outcome::Refused | Outcome::AuthRejected => self.editing = false,
        }
    }

    fn wrote(&mut self, text: &str, now: Instant) {
        self.last_write = now;
        self.failures = 0;
        self.hop_failures = 0;
        self.changed = (self.text != text).then_some(now);
        self.shown = Some(text.to_owned());
    }

    /// Whether this surface goes on for the run.
    fn retry(&mut self, asked: Duration, now: Instant) -> bool {
        self.failures += 1;
        self.not_before = now + asked;
        self.failures < MAX_FAILURES && asked <= LONGEST_WAIT
    }

    fn hop_retry(&mut self, now: Instant) -> bool {
        self.hop_failures += 1;
        self.not_before = now + HOP_RETRY;
        self.hop_failures < MAX_HOP_FAILURES
    }
}

#[cfg(test)]
#[path = "machine_tests.rs"]
mod tests;
