//! Which run a wait is for, also when its work moves to another account and goes on in the next run.

use goat2_contracts::{LogEvent, LogLine, RunFinished, RunId, account_move};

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
                // Moved to another account: its work goes on in the next run.
                if account_move::ended(f) {
                    self.run = None;
                    return None;
                }
                Some(f.clone())
            }
            _ => None,
        }
    }

    /// The awaited run's finish in a thread's log, when a run is pinned and it has finished: for a
    /// finish written before the watch began or dropped by a lagging broadcast.
    pub fn in_log(&self, lines: Vec<LogLine>) -> Option<RunFinished> {
        let mut watch = self.clone();
        watch.run.as_ref()?;
        let mut started = false;
        lines.into_iter().find_map(|line| {
            // Runs before the awaited one never stand in for it, also once a move cleared the pin.
            started |= matches!(&line.event, LogEvent::RunStarted(s) if Some(&s.run_id) == self.run.as_ref())
                || matches!(&line.event, LogEvent::RunFinished(f) if Some(&f.run_id) == self.run.as_ref());
            started.then(|| watch.line(&line.event)).flatten()
        })
    }
}
