//! What a person's live view needs of [ChromeExtensionEngine]: the tabs a thread holds, and paced pictures of them.

use super::*;
use crate::direct_cdp::script_effect::watching;
use std::sync::Weak;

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
    next_picture: StdMutex<HashMap<String, Instant>>,
}

impl LiveTabs {
    pub(super) fn connected(&self, profile_key: &str, browser: &Arc<Browser>) {
        let mut browsers = self.browsers.lock().unwrap_or_else(|e| e.into_inner());
        browsers.insert(profile_key.to_owned(), Arc::downgrade(browser));
    }

    pub(super) fn turn_ended(&self, thread_key: &str) {
        let mut consents = self.consents.lock().unwrap_or_else(|e| e.into_inner());
        consents.retain(|(thread, _), _| thread != thread_key);
    }

    /// When the next picture of the tab may be taken. That time is then taken.
    fn reserve(&self, tab_id: &str) -> Instant {
        let now = Instant::now();
        let mut next = self.next_picture.lock().unwrap_or_else(|e| e.into_inner());
        next.retain(|_, at| *at > now);
        let at = next.get(tab_id).copied().unwrap_or(now);
        next.insert(tab_id.to_owned(), at + PICTURE_EVERY);
        at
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
    pub(crate) fn has_live_consent(&self, tab: &ScreenTabRef, ask: impl FnOnce() -> bool) -> bool {
        let key = (
            tab.thread_id.as_str().to_owned(),
            tab.tab_id.as_str().to_owned(),
        );
        let now = Instant::now();
        let consents = || self.live.consents.lock().unwrap_or_else(|e| e.into_inner());
        if consents().get(&key).is_some_and(|until| *until > now) {
            return true;
        }
        if !ask() {
            return false;
        }
        let mut consents = consents();
        consents.retain(|_, until| *until > now);
        consents.insert(key, now + CONSENT_KEPT);
        true
    }

    /// One picture of a tab for its owner's live view.
    pub(crate) async fn live_frame(
        &self,
        thread_key: &ScreenRelayThreadKey,
        tab: &ScreenTabRef,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        let at = self.live.reserve(tab.tab_id.as_str());
        if at >= deadline {
            return TabSend::NotSent;
        }
        tokio::time::sleep_until(at).await;
        let sent = watching(self.send(thread_key, request, deadline)).await;
        self.live.rest(tab.tab_id.as_str());
        sent
    }
}
