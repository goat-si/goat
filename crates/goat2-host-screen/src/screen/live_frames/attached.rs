//! Tabs in the person's own Chrome or Aside, through the browser extension. A live view shows them and
//! nothing more: control, navigation and close in [BrowserLiveFramesHub] only ever reach GOAT browser's tabs.

use super::*;
use crate::screen::engines::chrome::live::LocalOwnerTabResolution;
use crate::screen::engines::chrome_authorizer::ChromeAction;
use crate::screen::engines::{ChromeExtensionEngine, RoutingTabPort};
use goat2_contracts::BrowserEngine;
use goat2_contracts::screen_relay::ScreenRelayThreadKey;

pub(super) enum AttachedResolve {
    Tab(ScreenTabRef),
    Private,
    None,
}

pub(super) struct AttachedTabs {
    router: Arc<RoutingTabPort>,
    chrome: Arc<ChromeExtensionEngine>,
}

impl AttachedTabs {
    pub(super) fn on_viewer_subscribed(&self, tab_id: Option<&str>) {
        // Only explicit Follow-Active (`chrome:follow-active`) or explicit `chrome:*` tab ids
        // request passive mirror leases; unscoped cards (`None`) never attach to the user's browser.
        if tab_id.is_some_and(|id| id == FOLLOW_ACTIVE_TAB_ID || id.starts_with("chrome:")) {
            self.chrome.on_local_preview_subscribe(tab_id);
        }
    }

    pub(super) fn on_viewer_unsubscribed(&self, tab_id: Option<&str>) {
        if tab_id.is_some_and(|id| id == FOLLOW_ACTIVE_TAB_ID || id.starts_with("chrome:")) {
            self.chrome.on_local_preview_unsubscribe(tab_id);
        }
    }

    /// Resolves `tab_id` (or Follow-Active when `None`).
    /// - Remote/non-local-owner viewers require active `ChromeAuthorizer::context()` consent.
    /// - Authenticated local-owner sidebar viewers resolve pinned external tabs or Follow-Active
    ///   across idle periods while strictly enforcing `Private` wipes on payment/OAuth/incognito/
    ///   internal URLs and `devtools_open`.
    pub(super) fn resolve(
        &self,
        thread: &ThreadId,
        tab_id: Option<&str>,
        local_owner: bool,
    ) -> AttachedResolve {
        if local_owner {
            let key = TabPort::thread_key(&*self.router, thread)
                .map(|k| k.as_str().to_owned())
                .unwrap_or_else(|| thread.as_str().to_owned());
            return match self.chrome.resolve_local_owner_tab(&key, tab_id) {
                LocalOwnerTabResolution::Tab(tab) => AttachedResolve::Tab(tab),
                LocalOwnerTabResolution::Private => AttachedResolve::Private,
                LocalOwnerTabResolution::None => AttachedResolve::None,
            };
        }
        let Some(key) = TabPort::thread_key(&*self.router, thread) else {
            return AttachedResolve::None;
        };
        let open = self.chrome.live_tabs(key.as_str()).into_iter();
        let found = open
            .filter(|tab| tab_id.is_none_or(|wanted| tab.tab_id.as_str() == wanted))
            .filter_map(|tab| {
                let (seq, engine, _, profile) = self.router.handoff_route(thread, &tab)?;
                let ask = || {
                    let action = ChromeAction::UseClaimedTab;
                    let asked = self
                        .router
                        .chrome_context(thread, profile.as_deref(), action);
                    asked.is_some()
                };
                let may_show =
                    engine == BrowserEngine::Chrome && self.chrome.has_live_consent(&tab, ask);
                may_show.then_some((seq, tab))
            })
            .max_by_key(|(seq, _)| *seq)
            .map(|(_, tab)| tab);
        match found {
            Some(tab) => AttachedResolve::Tab(tab),
            None => AttachedResolve::None,
        }
    }

    pub(super) async fn live_cast(
        &self,
        tab: &ScreenTabRef,
        width: u32,
        local_owner: bool,
    ) -> Option<CastFeed> {
        self.router.apply_external_browser_policy().await;
        self.chrome.live_cast(tab, width, local_owner).await
    }

    /// A picture of `tab`, unless it stopped being the thread's to show while it was taken.
    pub(super) async fn live_frame(
        &self,
        thread: &ThreadId,
        tab: &ScreenTabRef,
        request: ScreenTabRequest,
        deadline: Instant,
        local_owner: bool,
    ) -> TabSend {
        let Some(key) = ScreenRelayThreadKey::new(tab.thread_id.as_str()) else {
            return TabSend::Unavailable;
        };
        self.router.apply_external_browser_policy().await;
        let sent = self
            .chrome
            .live_frame(&key, tab, request, deadline, local_owner)
            .await;
        match self.resolve(thread, Some(tab.tab_id.as_str()), local_owner) {
            AttachedResolve::Tab(current) if current == *tab => sent,
            AttachedResolve::Private => TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::RedactionRefused,
                receipt: None,
                diagnostic: None,
            }),
            _ => TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::TabClosed,
                receipt: None,
                diagnostic: None,
            }),
        }
    }
}

impl BrowserLiveFramesHub {
    /// Also shows the tabs in the person's own browser.
    pub fn show_attached(&self, router: Arc<RoutingTabPort>, chrome: Arc<ChromeExtensionEngine>) {
        chrome.set_live_frames_hooks(Arc::clone(&self.signal), Arc::clone(&self.wake));
        let attached = AttachedTabs { router, chrome };
        let existing_local: Vec<Option<String>> = self
            .viewers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|v| v.watch.local_owner)
            .map(|v| v.watch.tab_id.clone())
            .collect();
        if self.attached.set(attached).is_ok()
            && let Some(attached) = self.attached.get()
        {
            for tab_id in existing_local {
                attached.on_viewer_subscribed(tab_id.as_deref());
            }
        }
    }
}
