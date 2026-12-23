//! A scripted in-process backend for the routing and install tests: open answers `tab-<n>` with the URL and the
//! browser the host would run, observe, click and close answer ok, everything else is refused
//! `unsupported_op`. It counts every call, so a test proves a request never reached the headless browser.

use super::*;
use goat2_contracts::screen_relay::{ScreenBrowserPolicy, ScreenRelayTabId, ScreenRelayValue};
use std::sync::atomic::{AtomicU64, AtomicUsize};

#[derive(Default)]
pub(super) struct Scripted {
    calls: AtomicUsize,
    next_tab: AtomicU64,
    policy: Mutex<Option<ScreenBrowserPolicy>>,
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
        *self.policy.lock().unwrap_or_else(|e| e.into_inner()) = Some(policy);
    }

    pub(super) fn send(
        &self,
        config: &HeadlessBrowserConfig,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
    ) -> TabSend {
        self.calls.fetch_add(1, Ordering::SeqCst);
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
                ok(
                    Some(tab_ref),
                    Some(json!({"url": url.as_str(), "browser": browser})),
                )
            }
            ScreenTabRequest::Observe { .. } => ok(
                None,
                Some(json!({"url": "http://127.0.0.1:4123/", "title": "Example Page"})),
            ),
            ScreenTabRequest::Click { .. } => ok(None, Some(json!({"clicked": true}))),
            ScreenTabRequest::Close { .. } => ok(None, None),
            ScreenTabRequest::ListTabs {} => {
                let open = self.next_tab.load(Ordering::SeqCst);
                let tabs: Vec<_> = (1..=open)
                    .map(|n| json!({"tabId": format!("tab-{n}")}))
                    .collect();
                ok(None, Some(json!({ "tabs": tabs })))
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
            }),
        }
    }
}
