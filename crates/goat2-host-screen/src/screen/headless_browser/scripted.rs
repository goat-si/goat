//! A scripted in-process backend for the routing and install tests: open answers `tab-<n>` with the URL and the
//! browser the host would run, list_tabs names the open tabs, observe, click and close answer ok (`tab_closed` for a
//! tab [Scripted::drop_tab] took away), everything else is refused `unsupported_op`. It counts every call, so a test
//! proves a request never reached the headless browser.

use super::*;
use goat2_contracts::screen_relay::{ScreenBrowserPolicy, ScreenRelayTabId, ScreenRelayValue};
use std::sync::atomic::{AtomicU64, AtomicUsize};

#[derive(Default)]
pub(super) struct Scripted {
    calls: AtomicUsize,
    next_tab: AtomicU64,
    policy: Mutex<Option<ScreenBrowserPolicy>>,
    /// Open tabs: thread key and tab id.
    tabs: Mutex<Vec<(String, String)>>,
    dropped: Mutex<Vec<String>>,
}

fn ok(tab_ref: Option<ScreenTabRef>, value: Option<serde_json::Value>) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref,
        value: value.and_then(ScreenRelayValue::new),
        truncated: false,
        receipt: None,
    })
}

impl Scripted {
    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub(super) fn policy(&self) -> Option<ScreenBrowserPolicy> {
        self.policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(super) fn set_browser_policy(&self, policy: ScreenBrowserPolicy) {
        if !policy.agent_access {
            self.tabs.lock().unwrap().clear();
        }
        *self.policy.lock().unwrap_or_else(|e| e.into_inner()) = Some(policy);
    }

    pub(super) fn add_tab(&self, thread_key: &str, tab_id: &str) {
        self.tabs
            .lock()
            .unwrap()
            .push((thread_key.to_owned(), tab_id.to_owned()));
    }

    pub(super) fn drop_tab(&self, tab_id: &str) {
        self.tabs.lock().unwrap().retain(|(_, id)| id != tab_id);
        self.dropped.lock().unwrap().push(tab_id.to_owned());
    }

    pub(super) fn send(
        &self,
        config: &HeadlessBrowserConfig,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
    ) -> TabSend {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(tab) = request_tab(&request)
            && self
                .dropped
                .lock()
                .unwrap()
                .iter()
                .any(|id| id == tab.tab_id.as_str())
        {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::TabClosed,
                receipt: None,
                diagnostic: None,
            });
        }
        match request {
            ScreenTabRequest::Open { url } => {
                let n = self.next_tab.fetch_add(1, Ordering::SeqCst) + 1;
                let tab_ref = ScreenTabRef {
                    thread_id: ThreadId::new(thread_key.as_str()),
                    tab_id: ScreenRelayTabId::new(format!("tab-{n}")).expect("tab id"),
                    generation: 1,
                };
                let browser = config
                    .explicit_or_cached_browser()
                    .map(|path| path.to_string_lossy().into_owned());
                self.add_tab(thread_key.as_str(), tab_ref.tab_id.as_str());
                ok(
                    Some(tab_ref),
                    Some(json!({"url": url.as_str(), "browser": browser})),
                )
            }
            ScreenTabRequest::ListTabs {} => {
                let tabs: Vec<_> = self
                    .tabs
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(thread, _)| thread == thread_key.as_str())
                    .map(|(_, id)| json!({"tabId": id}))
                    .collect();
                ok(None, Some(json!({"tabs": tabs})))
            }
            ScreenTabRequest::Observe { .. } => ok(
                None,
                Some(json!({"url": "http://127.0.0.1:4123/", "title": "Example Page"})),
            ),
            ScreenTabRequest::Click { .. } => ok(None, Some(json!({"clicked": true}))),
            ScreenTabRequest::Close { tab_ref, .. } => {
                self.tabs
                    .lock()
                    .unwrap()
                    .retain(|(_, id)| id != tab_ref.tab_id.as_str());
                ok(None, None)
            }
            ScreenTabRequest::SelectTab {
                tab_id: Some(tab_id),
                ..
            } => ok(
                Some(ScreenTabRef {
                    thread_id: ThreadId::new(thread_key.as_str()),
                    tab_id,
                    generation: 1,
                }),
                None,
            ),
            _ => TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::UnsupportedOp,
                receipt: None,
                diagnostic: None,
            }),
        }
    }
}
