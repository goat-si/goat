//! What a mirrored program is doing, decided from the evidence of one terminal epoch.
//!
//! Evidence counts in a fixed order: the exit, a prompt on the live screen, the program's own OSC 7501 report, a footer on
//! the live screen, the window title. Being silent is never evidence of being done: a working program that stops changing
//! becomes [TerminalActivity::Unknown].
//!
//! The caller sends a [Sample] whenever something changed, a second one shortly after a sample that shows rest (rest needs
//! two), and calls [ActivityReducer::tick] at least every few seconds. A longer gap between calls than [WAKE_JUMP_MS] is
//! read as the machine having slept.

/// A CLI shows an idle-looking first screen before it starts working, so rest is not reported this early in an epoch.
pub const STARTUP_SUPPRESSION_MS: u64 = 30_000;
/// A working program that changed nothing for this long is no longer known to be working.
pub const SILENCE_MS: u64 = 60_000;
/// A larger jump between two calls means the machine slept or this task did not run.
pub const WAKE_JUMP_MS: u64 = 10_000;
/// Two samples of the same rest count only when they are at least this far apart, so one burst never confirms itself.
pub const REST_SAMPLE_GAP_MS: u64 = 250;
/// A reader this many events behind works from evidence that is too old.
pub const EVENT_LAG_LIMIT: u64 = 256;

/// One moment on both clocks. The monotonic clock stands still during sleep on some systems and runs on others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub mono_ms: u64,
    pub wall_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerminalActivity {
    Failed,
    BlockedApproval,
    BlockedQuestion,
    Working,
    Done,
    Idle,
    Unknown,
}

impl TerminalActivity {
    fn is_rest(self) -> bool {
        matches!(self, Self::Done | Self::Idle)
    }
}

/// Why the activity is what it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cause {
    Exit,
    Prompt,
    Program,
    Footer,
    Title,
    /// Nothing seen yet, or nothing on screen that says anything.
    NoEvidence,
    /// The program looks at rest, but the epoch is younger than [STARTUP_SUPPRESSION_MS].
    Starting,
    /// One sample shows rest; the second has not come yet.
    Settling,
    /// Was working, then nothing changed for [SILENCE_MS].
    Silence,
    /// The process ended without saying that its work was complete.
    Detached,
    Woke,
    EventsLost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitFacts {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    /// The program said that its work was complete before it ended.
    pub completed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PromptKind {
    Approval,
    Question,
}

/// The program's own OSC 7501 state. `Blocked`: it did not say on what, or it waits for a sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProgramReport {
    Idle,
    Working,
    Done,
    Error,
    BlockedPermission,
    Blocked,
}

/// What a footer or a title can tell. Neither can say that work is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScreenHint {
    Working,
    Idle,
}

/// All evidence at one moment. `None` means that this kind of evidence is absent now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub at: Moment,
    pub output_seq: u64,
    pub exit: Option<ExitFacts>,
    /// A prompt on the live screen, never one found in scrollback.
    pub prompt: Option<PromptKind>,
    pub program: Option<ProgramReport>,
    pub footer: Option<ScreenHint>,
    pub title: Option<ScreenHint>,
}

impl Sample {
    fn same_evidence(&self, other: &Self) -> bool {
        Self {
            at: other.at,
            ..*self
        } == *other
    }

    /// The first evidence in the fixed order.
    fn verdict(&self) -> (TerminalActivity, Cause) {
        use TerminalActivity as A;
        if let Some(exit) = self.exit {
            return match exit {
                ExitFacts {
                    signal: Some(_), ..
                } => (A::Failed, Cause::Exit),
                ExitFacts { code: Some(0), .. } if exit.completed => (A::Done, Cause::Exit),
                ExitFacts {
                    code: Some(0) | None,
                    ..
                } => (A::Unknown, Cause::Detached),
                ExitFacts { .. } => (A::Failed, Cause::Exit),
            };
        }
        if let Some(prompt) = self.prompt {
            return match prompt {
                PromptKind::Approval => (A::BlockedApproval, Cause::Prompt),
                PromptKind::Question => (A::BlockedQuestion, Cause::Prompt),
            };
        }
        if let Some(program) = self.program {
            let activity = match program {
                ProgramReport::Idle => A::Idle,
                ProgramReport::Working => A::Working,
                ProgramReport::Done => A::Done,
                ProgramReport::Error => A::Failed,
                ProgramReport::BlockedPermission => A::BlockedApproval,
                ProgramReport::Blocked => A::BlockedQuestion,
            };
            return (activity, Cause::Program);
        }
        for (hint, cause) in [(self.footer, Cause::Footer), (self.title, Cause::Title)] {
            match hint {
                Some(ScreenHint::Working) => return (A::Working, cause),
                Some(ScreenHint::Idle) => return (A::Idle, cause),
                None => {}
            }
        }
        (A::Unknown, Cause::NoEvidence)
    }
}

/// How far a subscriber of terminal events is behind: events waiting in its queue, and events it lost (the count of a
/// `Lagged` error, where one lost event already means that the queue overflowed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EventLag {
    pub queued: u64,
    pub lost: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityReport {
    pub epoch: u64,
    pub activity: TerminalActivity,
    pub cause: Cause,
    /// Nothing changed for [SILENCE_MS] while the program still runs.
    pub stale: bool,
}

/// Why every ticket issued so far must be voided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketsVoid {
    NewEpoch,
    Exit,
    Woke,
    EventsLost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "void the tickets when `void_tickets` is set"]
pub struct Reduction {
    pub report: ActivityReport,
    pub void_tickets: Option<TicketsVoid>,
}

#[derive(Debug, Clone, Copy)]
struct Rest {
    activity: TerminalActivity,
    first_ms: u64,
    confirmed: bool,
}

#[derive(Debug)]
pub struct ActivityReducer {
    started: Moment,
    last: Moment,
    sample: Option<Sample>,
    changed_ms: u64,
    rest: Option<Rest>,
    report: ActivityReport,
    ended: bool,
}

impl ActivityReducer {
    pub fn new(epoch: u64, started: Moment) -> Self {
        Self {
            started,
            last: started,
            sample: None,
            changed_ms: started.mono_ms,
            rest: None,
            report: ActivityReport {
                epoch,
                activity: TerminalActivity::Unknown,
                cause: Cause::NoEvidence,
                stale: false,
            },
            ended: false,
        }
    }

    pub fn report(&self) -> ActivityReport {
        self.report
    }

    /// The terminal was attached again or restarted: nothing from the epoch before counts. Naming the current epoch
    /// again changes nothing.
    pub fn begin_epoch(&mut self, epoch: u64, started: Moment) -> Reduction {
        if epoch == self.report.epoch {
            return self.keep(None);
        }
        *self = Self::new(epoch, started);
        self.keep(Some(TicketsVoid::NewEpoch))
    }

    /// Takes the evidence of `epoch` at one moment. A sample of another epoch is ignored, and so is one from before the
    /// last call unless it holds the exit: that is often the last thing there is to see.
    pub fn observe(&mut self, epoch: u64, sample: Sample) -> Reduction {
        let late = sample.at.mono_ms < self.last.mono_ms;
        if self.ended || epoch != self.report.epoch || (late && sample.exit.is_none()) {
            return self.keep(None);
        }
        let woke = !late && self.advance(sample.at);
        if !self.sample.is_some_and(|last| last.same_evidence(&sample)) {
            self.changed_ms = sample.at.mono_ms;
        }
        self.sample = Some(sample);
        self.count_rest(&sample);
        self.evaluate(sample.at.mono_ms);
        if sample.exit.is_some() {
            self.ended = true;
            return self.keep(Some(TicketsVoid::Exit));
        }
        self.keep(woke.then_some(TicketsVoid::Woke))
    }

    /// Time passed without new evidence.
    pub fn tick(&mut self, at: Moment) -> Reduction {
        if self.ended || at.mono_ms < self.last.mono_ms {
            return self.keep(None);
        }
        if self.advance(at) {
            self.forget_evidence(Cause::Woke, at.mono_ms);
            return self.keep(Some(TicketsVoid::Woke));
        }
        self.evaluate(at.mono_ms);
        self.keep(None)
    }

    /// The caller's event queue overflowed or is [EVENT_LAG_LIMIT] events long: what is known is too old to act on.
    pub fn observe_lag(&mut self, lag: EventLag) -> Reduction {
        if self.ended || (lag.lost == 0 && lag.queued < EVENT_LAG_LIMIT) {
            return self.keep(None);
        }
        self.forget_evidence(Cause::EventsLost, self.last.mono_ms);
        self.keep(Some(TicketsVoid::EventsLost))
    }

    fn keep(&self, void_tickets: Option<TicketsVoid>) -> Reduction {
        Reduction {
            report: self.report,
            void_tickets,
        }
    }

    /// Moves the clocks on; true when they say that the machine slept. Sleep shows either as a long gap between two
    /// calls or, where the monotonic clock stands still meanwhile, as the wall clock running ahead of it.
    fn advance(&mut self, at: Moment) -> bool {
        let last = std::mem::replace(&mut self.last, at);
        let mono = i128::from(at.mono_ms) - i128::from(last.mono_ms);
        let wall = i128::from(at.wall_ms) - i128::from(last.wall_ms);
        let limit = i128::from(WAKE_JUMP_MS);
        let woke = mono > limit || (wall - mono).abs() > limit;
        if woke {
            self.rest = None;
        }
        woke
    }

    fn forget_evidence(&mut self, cause: Cause, now_ms: u64) {
        self.sample = None;
        self.rest = None;
        self.changed_ms = now_ms;
        self.set(TerminalActivity::Unknown, cause, false);
    }

    fn count_rest(&mut self, sample: &Sample) {
        let (activity, _) = sample.verdict();
        let now_ms = sample.at.mono_ms;
        self.rest = activity.is_rest().then(|| match self.rest {
            Some(rest) if rest.activity == activity => Rest {
                confirmed: rest.confirmed
                    || now_ms.saturating_sub(rest.first_ms) >= REST_SAMPLE_GAP_MS,
                ..rest
            },
            _ => Rest {
                activity,
                first_ms: now_ms,
                confirmed: false,
            },
        });
    }

    fn evaluate(&mut self, now_ms: u64) {
        let Some(sample) = self.sample else {
            return;
        };
        let (activity, cause) = sample.verdict();
        if sample.exit.is_some() {
            return self.set(activity, cause, false);
        }
        let stale = now_ms.saturating_sub(self.changed_ms) >= SILENCE_MS;
        if activity == TerminalActivity::Working && stale {
            return self.set(TerminalActivity::Unknown, Cause::Silence, true);
        }
        if !activity.is_rest() {
            return self.set(activity, cause, stale);
        }
        if now_ms.saturating_sub(self.started.mono_ms) < STARTUP_SUPPRESSION_MS {
            return self.set(TerminalActivity::Unknown, Cause::Starting, stale);
        }
        if self.rest.is_some_and(|rest| rest.confirmed) {
            return self.set(activity, cause, stale);
        }
        // One sample of rest: a program known to be working or at rest stays so until the second. Anything else
        // (a prompt that is gone, a failure) must not be shown on.
        let before = self.report.activity;
        let waiting_ms = self
            .rest
            .map_or(0, |rest| now_ms.saturating_sub(rest.first_ms));
        if (before != TerminalActivity::Working && !before.is_rest()) || waiting_ms >= SILENCE_MS {
            self.set(TerminalActivity::Unknown, Cause::Settling, stale);
        }
    }

    fn set(&mut self, activity: TerminalActivity, cause: Cause, stale: bool) {
        self.report = ActivityReport {
            activity,
            cause,
            stale,
            ..self.report
        };
    }
}
