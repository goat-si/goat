//! Tabs an agent holds in the person's own Chrome or Aside, through the browser extension. A live view shows them and
//! nothing more: control, navigation and close in [BrowserLiveFramesHub] only ever reach GOAT browser's tabs.

use super::*;
use crate::screen::engines::chrome_authorizer::ChromeAction;
use crate::screen::engines::{ChromeExtensionEngine, RoutingTabPort};
use goat2_contracts::BrowserEngine;

pub(super) struct AttachedTabs {
    router: Arc<RoutingTabPort>,
    chrome: Arc<ChromeExtensionEngine>,
}

impl AttachedTabs {
    /// The thread's tab named `tab_id`, or its newest one, while the owner's consent for it holds.
    pub(super) fn resolve(&self, thread: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef> {
        let key = TabPort::thread_key(&*self.router, thread)?;
        let open = self.chrome.live_tabs(key.as_str()).into_iter();
        open.filter(|tab| tab_id.is_none_or(|wanted| tab.tab_id.as_str() == wanted))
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
            .map(|(_, tab)| tab)
    }

    /// A picture of `tab`, unless it stopped being the thread's to show while it was taken.
    pub(super) async fn live_frame(
        &self,
        thread: &ThreadId,
        tab: &ScreenTabRef,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        let Some(key) = TabPort::thread_key(&*self.router, thread) else {
            return TabSend::Unavailable;
        };
        self.router.apply_external_browser_policy().await;
        let sent = self.chrome.live_frame(&key, tab, request, deadline).await;
        if self.resolve(thread, Some(tab.tab_id.as_str())).as_ref() == Some(tab) {
            return sent;
        }
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::TabClosed,
            receipt: None,
            diagnostic: None,
        })
    }
}

impl BrowserLiveFramesHub {
    /// Also shows the tabs threads hold in the person's own browser.
    pub fn show_attached(&self, router: Arc<RoutingTabPort>, chrome: Arc<ChromeExtensionEngine>) {
        let _ = self.attached.set(AttachedTabs { router, chrome });
    }
}
