//! The seam between the shared engine and one platform message target, the outcomes every platform maps its answers
//! to, and the per-connection breaker for typing calls.

use std::time::Duration;

use async_trait::async_trait;
use tokio::time::Instant;

/// How one progress call ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome<T = ()> {
    Done(T),
    /// The platform asked to wait, or a call that is safe to repeat failed.
    RetryAfter(Duration),
    /// The platform rejected the bot token.
    AuthRejected,
    /// GOAT's own credential, lease or bridge was not ready. Never held against the bot, and nothing was sent.
    HopUnavailable,
    /// The message no longer exists.
    Gone,
    Refused,
    /// A post that may have landed: never sent again.
    Ambiguous,
}

impl<T> Outcome<T> {
    pub(crate) fn map<U>(self, value: impl FnOnce(T) -> U) -> Outcome<U> {
        match self {
            Self::Done(done) => Outcome::Done(value(done)),
            Self::RetryAfter(wait) => Outcome::RetryAfter(wait),
            Self::AuthRejected => Outcome::AuthRejected,
            Self::HopUnavailable => Outcome::HopUnavailable,
            Self::Gone => Outcome::Gone,
            Self::Refused => Outcome::Refused,
            Self::Ambiguous => Outcome::Ambiguous,
        }
    }
}

/// Why a call has no answer from the platform, or what the platform refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HopError {
    /// The platform answered with an error.
    Platform {
        status: u16,
        detail: String,
        retry_after: Option<Duration>,
    },
    /// Nothing was sent. The wait is set when the way there asked for one.
    NotSent(Option<Duration>),
    /// The bridge refuses this target for good.
    Forbidden,
    /// No answer: the platform may have acted.
    Unknown,
}

/// The platform's id of a posted message.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct LiveHandle(pub(crate) String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LiveChange {
    /// New text; the message stays live.
    Edit(String),
    /// Last text; the message stays without controls.
    Close(String),
    Delete,
}

/// Timing of one target. The only tuning that differs between connection modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cadence {
    pub(crate) typing: Duration,
    /// Keep typing once the message is visible.
    pub(crate) typing_with_message: bool,
    pub(crate) first_message: Duration,
    pub(crate) edit: Duration,
}

/// One conversation's target on one platform.
#[async_trait]
pub(crate) trait LiveTransport: Send + Sync {
    fn cadence(&self) -> Cadence;
    /// Whether the message's controls (Stop) act on a run now.
    fn set_active(&self, _active: bool) {}
    /// Whether the message is still progress. An answer may have replaced it.
    fn shows_progress(&self, _handle: &LiveHandle) -> bool {
        true
    }
    async fn send_typing(&self) -> Outcome;
    /// The platform shows a status text beside the conversation. It takes the place of typing.
    fn shows_status(&self) -> bool {
        false
    }
    /// Some: show it. None: take away what this target showed. `Refused`: no status text here.
    async fn set_status(&self, _text: Option<&str>) -> Outcome {
        Outcome::Refused
    }
    /// A request of the run is answered with a card in the chat itself.
    fn asks_here(&self) -> bool {
        false
    }
    async fn post_or_stream(&self, text: &str) -> Outcome<LiveHandle>;
    async fn edit_or_delete(&self, handle: &LiveHandle, change: LiveChange) -> Outcome;
}

const FIRST_BACKOFF: Duration = Duration::from_secs(1);
const MAX_AUTH_BACKOFF: Duration = Duration::from_secs(300);
const MAX_TRANSIENT_BACKOFF: Duration = Duration::from_secs(60);
/// Telegram may delete a bot that keeps calling with a dead token.
const MAX_AUTH_FAILURES: u32 = 10;

/// Typing backoff shared by every conversation of one connection.
#[derive(Debug, Default)]
pub(crate) struct Breaker {
    until: Option<Instant>,
    transient: u32,
    auth: u32,
}

impl Breaker {
    /// None: go ahead. Some: how long to hold back.
    pub(crate) fn hold(&self, now: Instant) -> Option<Duration> {
        if self.auth >= MAX_AUTH_FAILURES {
            return Some(MAX_AUTH_BACKOFF);
        }
        self.until
            .map(|until| until.saturating_duration_since(now))
            .filter(|left| !left.is_zero())
    }

    pub(crate) fn record(&mut self, outcome: &Outcome, now: Instant) {
        let wait = match outcome {
            Outcome::Done(()) => {
                *self = Self::default();
                return;
            }
            Outcome::AuthRejected => {
                self.auth += 1;
                doubled(self.auth, MAX_AUTH_BACKOFF)
            }
            Outcome::RetryAfter(asked) => {
                self.transient += 1;
                (*asked).max(doubled(self.transient, MAX_TRANSIENT_BACKOFF))
            }
            _ => return,
        };
        self.until = Some(self.until.map_or(now + wait, |u| u.max(now + wait)));
    }

    pub(crate) fn suspended(&self) -> bool {
        self.auth >= MAX_AUTH_FAILURES
    }
}

fn doubled(failures: u32, cap: Duration) -> Duration {
    FIRST_BACKOFF
        .saturating_mul(1 << failures.saturating_sub(1).min(16))
        .min(cap)
}
