//! The status text a platform shows beside a conversation, as Slack does: when to write it, write it again and clear
//! it. Pure: [super::machine] asks before it looks at the progress message.

use std::time::Duration;

use tokio::time::Instant;

use super::transport::Outcome;

/// Slack drops a status after two minutes.
const REFRESH: Duration = Duration::from_secs(90);
const GAP: Duration = Duration::from_millis(1500);
/// While a status text shows, the progress message waits this long.
const MESSAGE_AFTER: Duration = Duration::from_secs(8);
const RETRY: Duration = Duration::from_secs(5);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
const MAX_FAILURES: u32 = 3;
const MAX_CLEARS: u32 = 3;

#[derive(Debug)]
pub(super) struct Status {
    text: String,
    shown: Option<String>,
    wrote_at: Option<Instant>,
    not_before: Instant,
    /// No status text for this run.
    off: bool,
    /// Something may show in the chat: a text, or the mark a platform without one falls back to.
    touched: bool,
    planned: bool,
    failures: u32,
    clears: u32,
}

impl Status {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            text: String::new(),
            shown: None,
            wrote_at: None,
            not_before: now,
            off: false,
            touched: false,
            planned: false,
            failures: 0,
            clears: 0,
        }
    }

    /// The status is the first line of the message's text.
    pub(super) fn set_text(&mut self, text: &str) {
        text.lines()
            .next()
            .unwrap_or_default()
            .clone_into(&mut self.text);
    }

    /// The plan has steps worth a message of its own.
    pub(super) fn set_planned(&mut self, planned: bool) {
        self.planned = planned;
    }

    pub(super) fn due(&self) -> Option<(Instant, String)> {
        if self.off || self.text.is_empty() {
            return None;
        }
        let at = self.wrote_at.map_or(self.not_before, |at| {
            let same = self.shown.as_ref() == Some(&self.text);
            at + if same { REFRESH } else { GAP }
        });
        Some((at.max(self.not_before), self.text.clone()))
    }

    /// How long the progress message waits. `first` is its delay without a status text.
    pub(super) fn message_after(&self, first: Duration) -> Duration {
        if self.off || self.planned {
            first
        } else {
            MESSAGE_AFTER
        }
    }

    /// The platform dropped the status because the bot wrote a message.
    pub(super) fn message_written(&mut self) {
        self.shown = None;
    }

    pub(super) fn wrote<T>(&mut self, text: &str, outcome: &Outcome<T>, now: Instant) {
        self.wrote_at = Some(now);
        self.touched |= !matches!(outcome, Outcome::HopUnavailable);
        match outcome {
            Outcome::Done(_) => {
                self.shown = Some(text.to_owned());
                self.failures = 0;
            }
            Outcome::RetryAfter(_) | Outcome::Ambiguous | Outcome::HopUnavailable => {
                self.failures += 1;
                self.off = self.failures >= MAX_FAILURES;
                self.not_before = now + wait(outcome);
            }
            Outcome::Refused | Outcome::Gone | Outcome::AuthRejected => self.off = true,
        }
    }

    /// When to clear what may show.
    pub(super) fn clear_due(&self) -> Option<Instant> {
        let at = self.wrote_at.filter(|_| self.clears == 0);
        self.touched.then_some(at.unwrap_or(self.not_before))
    }

    /// After this a follow-up run starts over.
    pub(super) fn cleared<T>(&mut self, outcome: &Outcome<T>, now: Instant) {
        self.clears += 1;
        let again = matches!(outcome, Outcome::RetryAfter(_) | Outcome::HopUnavailable);
        if again && self.clears < MAX_CLEARS {
            self.not_before = now + wait(outcome);
            return;
        }
        let text = std::mem::take(&mut self.text);
        *self = Self {
            text,
            planned: self.planned,
            ..Self::new(now)
        };
    }
}

fn wait<T>(outcome: &Outcome<T>) -> Duration {
    match outcome {
        Outcome::RetryAfter(asked) => (*asked).min(LONGEST_WAIT),
        _ => RETRY,
    }
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;
