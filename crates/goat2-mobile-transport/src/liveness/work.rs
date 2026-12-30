//! Whether something runs on a link: a request without its answer, a turn on the screen, or something just sent.
//!
//! A direct link tells its node ([DIRECT_LINK_ACTIVE](crate::pen::wire::DIRECT_LINK_ACTIVE)), which then pings every
//! second instead of every 15 s.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

use super::LinkStats;
use crate::svc::lock;

/// A link counts as working this long after the last thing ended, so that a row of requests is one piece of work.
pub const WORK_HOLD: Duration = Duration::from_secs(5);
/// A request without an answer is work for this long, unless its caller says how long it waits: some frames of the app
/// never get one.
pub const REQUEST_WORK_MAX: Duration = Duration::from_secs(60);
const MAX_REQUESTS: usize = 256;
/// Sending on a link that was silent for this long asks for an answer at once. An active one hears a ping every second.
pub const SILENCE_BEFORE_CHECK: Duration = Duration::from_millis(2_500);

#[derive(Debug, Default)]
struct State {
    /// The socket above the link reports what runs on it. A link nobody reports about always works.
    followed: bool,
    turn: bool,
    /// Until when each request without an answer counts.
    requests: HashMap<String, Instant>,
    hold_until: Option<Instant>,
    /// Something was sent that the writer has not looked at.
    sent: bool,
}

#[derive(Debug, Default)]
pub struct LinkWork {
    state: Mutex<State>,
    changed: Notify,
}

impl LinkWork {
    fn change(&self, f: impl FnOnce(&mut State, Instant)) {
        f(&mut lock(&self.state), Instant::now());
        self.changed.notify_one();
    }

    /// From now on the socket above reports.
    pub fn follow(&self) {
        self.change(|s, now| {
            s.followed = true;
            s.hold_until = Some(now + WORK_HOLD);
        });
    }

    /// The person did something that has no answer, such as a key in a terminal.
    pub fn touched(&self) {
        self.change(|s, now| {
            s.sent = true;
            s.hold_until = Some(now + WORK_HOLD);
        });
    }

    pub fn request_sent(&self, id: &str) {
        self.change(|s, now| {
            s.sent = true;
            s.requests.retain(|_, until| *until > now);
            if s.requests.len() < MAX_REQUESTS {
                s.requests.insert(id.to_owned(), now + REQUEST_WORK_MAX);
            }
            s.hold_until = Some(now + WORK_HOLD);
        });
    }

    /// Somebody waits up to timeout for this answer, unless it is already here.
    pub fn request_waits(&self, id: &str, timeout: Duration) {
        if lock(&self.state).requests.contains_key(id) {
            self.change(|s, now| {
                if let Some(until) = s.requests.get_mut(id) {
                    *until = now + timeout;
                }
            });
        }
    }

    pub fn request_answered(&self, id: &str) {
        if lock(&self.state).requests.contains_key(id) {
            self.change(|s, now| {
                s.requests.remove(id);
                s.hold_until = Some(now + WORK_HOLD);
            });
        }
    }

    pub fn waits_for_answers(&self) -> bool {
        !lock(&self.state).requests.is_empty()
    }

    /// Whether a turn runs in the thread on the screen.
    pub fn set_turn(&self, runs: bool) {
        if lock(&self.state).turn != runs {
            self.change(|s, now| {
                s.turn = runs;
                s.hold_until = Some(now + WORK_HOLD);
            });
        }
    }

    #[cfg(any(test, feature = "manual-clock"))]
    pub fn is_working(&self) -> bool {
        self.standing(Instant::now()).0
    }

    /// Whether something runs, and until when that holds by itself.
    fn standing(&self, now: Instant) -> (bool, Option<Instant>) {
        let s = lock(&self.state);
        if !s.followed || s.turn {
            return (true, None);
        }
        match s.requests.values().copied().chain(s.hold_until).max() {
            Some(until) if until > now => (true, Some(until)),
            _ => (false, None),
        }
    }
}

/// What the writer of a link has to do about its work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkChange {
    Began,
    Ended,
    /// Something was sent on a link that is suspiciously silent.
    SentIntoSilence,
}

/// Follows the work of one link for its writer.
pub(crate) struct WorkWatch {
    stats: Arc<LinkStats>,
    active: bool,
}

impl WorkWatch {
    pub(crate) fn new(stats: Arc<LinkStats>) -> Self {
        // As the node: a session starts active.
        Self {
            stats,
            active: true,
        }
    }

    /// Safe to drop and call again.
    pub(crate) async fn changed(&mut self) -> WorkChange {
        loop {
            let work = &self.stats.work;
            let (active, until) = work.standing(Instant::now());
            let sent = std::mem::take(&mut lock(&work.state).sent);
            if active != self.active {
                self.active = active;
                return if active {
                    WorkChange::Began
                } else {
                    WorkChange::Ended
                };
            }
            if sent && self.stats.silent_for() >= SILENCE_BEFORE_CHECK {
                return WorkChange::SentIntoSilence;
            }
            tokio::select! {
                () = work.changed.notified() => {}
                () = async {
                    match until {
                        Some(until) => tokio::time::sleep_until(until).await,
                        None => std::future::pending().await,
                    }
                } => {}
            }
        }
    }
}
