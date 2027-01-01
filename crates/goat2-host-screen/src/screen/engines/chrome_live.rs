//! What a person's live view needs of [ChromeExtensionEngine]: the tabs a thread holds, and paced pictures of them.

use super::*;
use crate::direct_cdp::script_effect::watching;
use std::sync::{
    Weak,
    atomic::{AtomicU64, Ordering},
};

/// The owner's consent is read from the whole thread log, so an answer counts this long. The end of a turn ends it at once.
const CONSENT_KEPT: Duration = Duration::from_secs(2);
/// How long a tab rests after a picture, however many views ask. Each takes about ten calls in the person's browser.
const PICTURE_EVERY: Duration = Duration::from_millis(500);

type TabKey = (String, String);

#[derive(Default)]
pub(super) struct LiveTabs {
    browsers: StdMutex<HashMap<String, Weak<Browser>>>,
    /// Until when each (thread key, tab id) may be shown without asking again.
    consents: StdMutex<HashMap<TabKey, Instant>>,
    /// Turns that ended, of any thread. Changed only under the lock of `consents`.
    turns_ended: AtomicU64,
    next_picture: StdMutex<HashMap<String, Instant>>,
}

impl LiveTabs {
    pub(super) fn connected(&self, profile_key: &str, browser: &Arc<Browser>) {
        let mut browsers = self.browsers.lock().unwrap_or_else(|e| e.into_inner());
        browsers.insert(profile_key.to_owned(), Arc::downgrade(browser));
    }

    pub(super) fn turn_ended(&self, thread_key: &str) {
        let mut consents = self.consents.lock().unwrap_or_else(|e| e.into_inner());
        self.turns_ended.fetch_add(1, Ordering::Relaxed);
        consents.retain(|(thread, _), _| thread != thread_key);
    }

    /// Whether the tab may be shown, by `ask` unless that was answered a moment ago. An answer from before a turn ended
    /// may be out of date, so it is asked for again.
    fn consented(&self, key: TabKey, ask: impl Fn() -> bool) -> bool {
        loop {
            let now = Instant::now();
            let consents = || self.consents.lock().unwrap_or_else(|e| e.into_inner());
            let ended = {
                let consents = consents();
                if consents.get(&key).is_some_and(|until| *until > now) {
                    return true;
                }
                self.turns_ended.load(Ordering::Relaxed)
            };
            if !ask() {
                return false;
            }
            let mut consents = consents();
            if self.turns_ended.load(Ordering::Relaxed) == ended {
                consents.retain(|_, until| *until > now);
                consents.insert(key, now + CONSENT_KEPT);
                return true;
            }
        }
    }

    /// When the next picture of the tab may be taken. That time is then taken, unless it is too late for `deadline`.
    fn reserve(&self, tab_id: &str, deadline: Instant) -> Option<Instant> {
        let now = Instant::now();
        let mut next = self.next_picture.lock().unwrap_or_else(|e| e.into_inner());
        next.retain(|_, at| *at > now);
        let at = next.get(tab_id).copied().unwrap_or(now);
        if at >= deadline {
            return None;
        }
        next.insert(tab_id.to_owned(), at + PICTURE_EVERY);
        Some(at)
    }

    fn rest(&self, tab_id: &str) {
        let from_now = Instant::now() + PICTURE_EVERY;
        let mut next = self.next_picture.lock().unwrap_or_else(|e| e.into_inner());
        let at = next.entry(tab_id.to_owned()).or_insert(from_now);
        *at = from_now.max(*at);
    }
}

impl ChromeExtensionEngine {
    /// The open tabs `thread_key` holds now. One that another thread took over is no longer among them.
    pub(crate) fn live_tabs(&self, thread_key: &str) -> Vec<ScreenTabRef> {
        let browsers: Vec<Arc<Browser>> = {
            let held = self.live.browsers.lock().unwrap_or_else(|e| e.into_inner());
            held.values().filter_map(Weak::upgrade).collect()
        };
        let mut tabs = Vec::new();
        for browser in browsers.iter().filter(|browser| !browser.is_closed()) {
            let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            let own = state.tabs.values().filter(|t| t.thread_key == thread_key);
            tabs.extend(own.filter_map(|t| {
                Some(ScreenTabRef {
                    thread_id: ThreadId::new(thread_key),
                    tab_id: ScreenRelayTabId::new(&t.tab_id)?,
                    generation: t.generation,
                })
            }));
        }
        tabs
    }

    /// Whether the owner lets the tab's thread use it, by `ask` unless that was answered a moment ago.
    pub(crate) fn has_live_consent(&self, tab: &ScreenTabRef, ask: impl Fn() -> bool) -> bool {
        let key = (
            tab.thread_id.as_str().to_owned(),
            tab.tab_id.as_str().to_owned(),
        );
        self.live.consented(key, ask)
    }

    /// One picture of a tab for its owner's live view.
    pub(crate) async fn live_frame(
        &self,
        thread_key: &ScreenRelayThreadKey,
        tab: &ScreenTabRef,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        let Some(at) = self.live.reserve(tab.tab_id.as_str(), deadline) else {
            return TabSend::NotSent;
        };
        tokio::time::sleep_until(at).await;
        let sent = watching(self.send(thread_key, request, deadline)).await;
        self.live.rest(tab.tab_id.as_str());
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_would_come_too_late_takes_no_time_from_the_next_one() {
        let live = LiveTabs::default();
        let now = Instant::now();
        let taken = live.reserve("7", now + PICTURE_EVERY).expect("free");
        for _ in 0..20 {
            assert_eq!(live.reserve("7", now + PICTURE_EVERY), None);
        }
        let later = live.reserve("7", now + 10 * PICTURE_EVERY);
        assert_eq!(later, Some(taken + PICTURE_EVERY));
    }

    #[test]
    fn a_consent_read_while_a_turn_ended_is_asked_for_again() {
        let live = LiveTabs::default();
        let key = || ("thread".to_owned(), "chrome:work:7".to_owned());
        let consent = std::cell::Cell::new(true);
        let ends_meanwhile = || {
            let answer = consent.replace(false);
            live.turn_ended("thread");
            answer
        };
        assert!(
            !live.consented(key(), ends_meanwhile),
            "the first answer is from before the turn ended"
        );
        assert!(!live.consented(key(), || false), "it was kept anyway");

        // Another thread's turn costs one more question and hides nothing.
        let asked = std::cell::Cell::new(0);
        let other_ends = || {
            asked.set(asked.get() + 1);
            if asked.get() == 1 {
                live.turn_ended("other");
            }
            true
        };
        assert!(live.consented(key(), other_ends));
        assert_eq!(asked.get(), 2);
        live.turn_ended("other");
        assert!(live.consented(key(), || false));
    }
}
