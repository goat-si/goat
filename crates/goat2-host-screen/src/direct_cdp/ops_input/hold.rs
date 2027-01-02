//! Keys and mouse buttons while they are down. Whatever ends the op, what it pressed is let go: the page would
//! otherwise see them held for good.

use super::super::tab::{OpError, TabHandle, TabLifecycleState};
use super::dispatch::{dispatch, key_params};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

const MAX_HOLD_MS: u64 = 10_000;
/// Time a held input needs after the hold, for the release and for a look at what it did.
const AFTER_HOLD: Duration = Duration::from_millis(1_000);
/// An op that was cancelled has no time of its own left for the release.
const LATE_RELEASE: Duration = Duration::from_secs(2);
/// How often a release that waits for a dialog looks whether the browser is still there.
const DIALOG_LOOK: Duration = Duration::from_secs(30);

/// The holdMs of a request. None: malformed.
pub(super) fn parse(raw: Option<&Value>) -> Option<Option<Duration>> {
    let Some(raw) = raw else {
        return Some(None);
    };
    let ms = raw.as_u64().filter(|ms| (1..=MAX_HOLD_MS).contains(ms))?;
    Some(Some(Duration::from_millis(ms)))
}

/// Whether the op would end before the hold does.
pub(super) fn too_long(handle: &TabHandle, hold: Option<Duration>) -> bool {
    hold.is_some_and(|hold| Instant::now() + hold + AFTER_HOLD > handle.deadline)
}

pub(super) enum Hold {
    Whole,
    /// A dialog holds the page: the release is queued behind it.
    Dialog,
    /// The person wants the tab, or it is gone.
    Cut,
}

/// What an op has down, each with the event that lets it go.
pub(super) struct Held<'a> {
    on: &'a TabHandle,
    down: Vec<(&'static str, Value)>,
}

impl<'a> Held<'a> {
    pub(super) fn new(on: &'a TabHandle) -> Self {
        Self {
            on,
            down: Vec::new(),
        }
    }

    /// Presses a key. The masks are the modifiers that are down with it, and those left when it goes up.
    pub(super) async fn key_down(
        &mut self,
        key: &str,
        mask: i64,
        after: i64,
    ) -> Result<(), OpError> {
        let press = key_params("keyDown", key, mask).ok_or(OpError::Failed)?;
        let release = key_params("keyUp", key, after).ok_or(OpError::Failed)?;
        self.press("Input.dispatchKeyEvent", press, release).await
    }

    /// A press without an answer may have landed, so it is noted first. One that meets an open dialog does not go out.
    pub(super) async fn press(
        &mut self,
        method: &'static str,
        press: Value,
        release: Value,
    ) -> Result<(), OpError> {
        if self.behind_dialog() {
            return Ok(());
        }
        self.down.push((method, release));
        dispatch(self.on, method, press).await
    }

    fn behind_dialog(&self) -> bool {
        self.on.with_tab(|tab| tab.dialog.is_some()) == Some(true)
    }

    /// Lets go of what was pressed last, which has to wait when a dialog is open.
    async fn release(&mut self) -> Result<Hold, OpError> {
        if self.behind_dialog() {
            return Ok(Hold::Dialog);
        }
        if let Some((method, release)) = self.down.last().cloned() {
            dispatch(self.on, method, release).await?;
            self.down.pop();
        }
        Ok(Hold::Whole)
    }

    /// Lets go of what was pressed last once the hold is over.
    pub(super) async fn release_after(&mut self, hold: Option<Duration>) -> Result<Hold, OpError> {
        match self.wait(hold).await {
            Hold::Whole => self.release().await,
            ended => Ok(ended),
        }
    }

    /// Lets go of the rest, and says how the input went. What cannot go out now is left to the drop: the input landed.
    pub(super) async fn end(mut self, pressed: Result<Hold, OpError>) -> Result<(), OpError> {
        while !self.down.is_empty() && matches!(self.release().await, Ok(Hold::Whole)) {}
        match pressed? {
            Hold::Cut => Err(OpError::Failed),
            Hold::Whole | Hold::Dialog => Ok(()),
        }
    }

    /// Waits while the input is down, and ends early when something else needs the page.
    async fn wait(&self, hold: Option<Duration>) -> Hold {
        let Some(hold) = hold else {
            return Hold::Whole;
        };
        let until = Instant::now() + hold;
        loop {
            let Some(changed) = self.on.with_tab(|tab| tab.changed.clone()) else {
                return Hold::Cut;
            };
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let (dialog, wanted) = self
                .on
                .with_tab(|tab| {
                    let person =
                        matches!(tab.lifecycle_state, TabLifecycleState::UserInControl { .. });
                    (tab.dialog.is_some(), person || tab.live.is_wanted())
                })
                .unwrap_or((false, true));
            if wanted {
                return Hold::Cut;
            }
            if dialog {
                return Hold::Dialog;
            }
            tokio::select! {
                () = tokio::time::sleep_until(until) => return Hold::Whole,
                () = &mut notified => {}
            }
        }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        if self.down.is_empty() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (browser, target) = (Arc::downgrade(&self.on.browser), self.on.target());
        let tab_id = self.on.tab_id.clone();
        let down = std::mem::take(&mut self.down);
        // Not under the fence of the call, which ends with it.
        runtime.spawn(async move {
            let browser = loop {
                let Some(browser) = browser.upgrade() else {
                    return;
                };
                let Some(changed) = browser.with_tab(&tab_id, |tab| tab.changed.clone()) else {
                    return;
                };
                let notified = changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                // Chrome of a person gives up on an input that waits behind a dialog.
                if browser.with_tab(&tab_id, |tab| tab.dialog.is_some()) != Some(true) {
                    break browser;
                }
                drop(browser);
                let _ = tokio::time::timeout(DIALOG_LOOK, notified).await;
            };
            let until = Instant::now() + LATE_RELEASE;
            let releases = down
                .into_iter()
                .rev()
                .map(|(method, release)| browser.transport.call(&target, method, release, until));
            futures_util::future::join_all(releases).await;
        });
    }
}

#[cfg(test)]
#[path = "hold_tests.rs"]
mod tests;
