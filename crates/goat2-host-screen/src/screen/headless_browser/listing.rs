//! Headless tabs in the thread's tab list ([TabRelay]'s records), and what a `tab_closed` refusal proves.
//!
//! The headless browser sends no events, so its list follows its answers: an opened or selected tab is added, a closed
//! one is told to every client, and its own ListTabs settles the rest.
//!
//! A refusal alone never closes a record, for either browser: the desktop also answers `tab_closed` for a page that is
//! missing for a moment (AutomationLiveFrameAction.ts). The browser's ListTabs decides.

use super::fallback::TabBackend;
use super::*;
use std::collections::HashSet;

/// How long a browser has to list its tabs when a refusal is checked.
const CONFIRM_DEADLINE: Duration = Duration::from_secs(2);

/// The ids a ListTabs answer names; None unless it is the whole list.
fn listed_ids(sent: &TabSend) -> Option<HashSet<String>> {
    let TabSend::Answered(ScreenTabOutcome::Ok {
        value: Some(value),
        truncated: false,
        ..
    }) = sent
    else {
        return None;
    };
    let tabs = value.as_value().get("tabs")?.as_array()?;
    tabs.iter()
        .map(|tab| tab.get("tabId")?.as_str().map(str::to_owned))
        .collect()
}

fn headless_ref(thread_key: &ScreenRelayThreadKey, tab_id: String) -> Option<ScreenTabRef> {
    Some(ScreenTabRef {
        thread_id: ThreadId::new(thread_key.as_str()),
        tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new(tab_id)?,
        // A headless tab keeps its first generation (direct_cdp).
        generation: 1,
    })
}

/// What a request can say about the tab list, read before the request is sent.
pub(super) struct ListNote {
    target: Option<ScreenTabRef>,
    closes: bool,
    lists: bool,
    /// The thread's headless tabs before the request: a tab opened while a list was on its way is not in it.
    before: Vec<ScreenTabRef>,
}

impl FallbackTabPort {
    pub(super) fn list_note(&self, thread: &ThreadId, request: &ScreenTabRequest) -> ListNote {
        let lists = matches!(request, ScreenTabRequest::ListTabs {});
        ListNote {
            target: request_tab(request).cloned(),
            closes: matches!(request, ScreenTabRequest::Close { .. }),
            lists,
            before: if lists {
                self.headless_refs(thread)
            } else {
                Vec::new()
            },
        }
    }

    fn headless_refs(&self, thread: &ThreadId) -> Vec<ScreenTabRef> {
        let tabs = self.desktop.headless_tabs(thread).into_iter();
        tabs.map(|entry| entry.tab_ref).collect()
    }

    /// Brings the list up to date with a browser's answer.
    pub(super) async fn note_answer(
        &self,
        thread: &ThreadId,
        thread_key: &ScreenRelayThreadKey,
        backend: TabBackend,
        note: ListNote,
        sent: &TabSend,
        deadline: Instant,
    ) {
        let headless = backend == TabBackend::Headless;
        match (sent, note.target) {
            (TabSend::Answered(ScreenTabOutcome::Ok { .. }), Some(tab))
                if headless && note.closes =>
            {
                self.desktop.tab_closed(&tab, false);
            }
            // A close is refused only for a tab its browser does not have. Whoever closed it still saw it, so every client
            // hears it even when this host had no record left.
            (
                TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::TabClosed,
                    ..
                }),
                Some(tab),
            ) => {
                if note.closes {
                    self.desktop.tab_closed(&tab, true);
                } else {
                    self.close_if_unlisted(thread_key, &tab, deadline).await;
                }
            }
            (
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: Some(tab), ..
                }),
                None,
            ) if headless => self.desktop.headless_opened(tab),
            (_, None) if headless && note.lists => {
                if let Some(ids) = listed_ids(sent) {
                    self.settle_headless(thread, thread_key, note.before, ids);
                }
            }
            _ => {}
        }
    }

    fn settle_headless(
        &self,
        thread: &ThreadId,
        thread_key: &ScreenRelayThreadKey,
        before: Vec<ScreenTabRef>,
        ids: HashSet<String>,
    ) {
        for tab in before {
            if !ids.contains(tab.tab_id.as_str()) {
                self.desktop.tab_closed(&tab, false);
            }
        }
        let known = self.headless_refs(thread);
        for id in ids {
            if !known.iter().any(|tab| tab.tab_id.as_str() == id)
                && let Some(tab) = headless_ref(thread_key, id)
            {
                self.desktop.headless_seen(&tab);
            }
        }
    }

    /// Closes the record of `tab` when the browser holding it no longer lists it. An answer that is no whole list
    /// leaves it open.
    async fn close_if_unlisted(
        &self,
        thread_key: &ScreenRelayThreadKey,
        tab: &ScreenTabRef,
        deadline: Instant,
    ) {
        let Some(headless) = self.desktop.listed_as_headless(tab) else {
            return;
        };
        let deadline = deadline.min(Instant::now() + CONFIRM_DEADLINE);
        // This host's own question, whatever became of the grant of the caller whose request was refused.
        let listed =
            crate::screen::admission::host_owned(self.list_tabs(thread_key, headless, deadline))
                .await;
        if listed.is_some_and(|ids| !ids.contains(tab.tab_id.as_str())) {
            self.desktop.tab_closed(tab, false);
        }
    }

    async fn list_tabs(
        &self,
        thread_key: &ScreenRelayThreadKey,
        headless: bool,
        deadline: Instant,
    ) -> Option<HashSet<String>> {
        let request = ScreenTabRequest::ListTabs {};
        let sent = if headless {
            let browser = self.headless.as_ref()?;
            browser.send(thread_key, request, deadline).await
        } else {
            let thread = self.desktop.thread_of(thread_key.as_str())?;
            self.desktop.send(&thread, request, deadline).await
        };
        listed_ids(&sent)
    }

    /// After a browser policy change: the headless browser closed every tab the policy no longer allows.
    pub(super) async fn recheck_headless(&self, agent_access: bool) {
        let mut threads: HashMap<String, Vec<ScreenTabRef>> = HashMap::new();
        for tab in self.desktop.all_headless_tabs() {
            let thread = tab.thread_id.as_str().to_owned();
            threads.entry(thread).or_default().push(tab);
        }
        for (thread_key, tabs) in threads {
            let ids = if agent_access {
                let Some(key) = ScreenRelayThreadKey::new(thread_key) else {
                    continue;
                };
                self.list_tabs(&key, true, Instant::now() + CONFIRM_DEADLINE)
                    .await
            } else {
                Some(HashSet::new())
            };
            let Some(ids) = ids else { continue };
            for tab in tabs {
                if !ids.contains(tab.tab_id.as_str()) {
                    self.desktop.tab_closed(&tab, false);
                }
            }
        }
    }
}
