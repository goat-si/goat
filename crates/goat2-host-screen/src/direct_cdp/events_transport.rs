//! External transport event loop (Chrome MV3 Native Messaging) split from `events.rs`.

use super::super::browser::Browser;
use super::super::tab::{TabEntry, is_blank_url, is_error_url};
use super::super::transport::{CdpEvent, TransportDetachReason, TransportEvent};
use super::COOP_REATTACH_WINDOW;
use std::sync::{Arc, Weak};
use tokio::sync::mpsc;
use tokio::time::Instant;

/// Event loop for external transports (`TransportEvent`) such as Chrome MV3 Native Messaging.
#[allow(dead_code)] // reason: wired by ChromeExtensionEngine in PR E4
pub(crate) async fn run_transport_events(
    browser: Weak<Browser>,
    mut events: mpsc::UnboundedReceiver<TransportEvent>,
) {
    while let Some(event) = events.recv().await {
        let Some(browser) = browser.upgrade() else {
            return;
        };
        handle_transport_event(&browser, event);
    }
    if let Some(browser) = browser.upgrade() {
        let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = state.tabs.keys().cloned().collect();
        for id in ids {
            state.drop_tab(&id);
        }
        drop(state);
        browser.attached.notify_waiters();
    }
}

/// `url` without its fragment: moving within a page keeps its document.
fn without_fragment(url: &str) -> &str {
    url.split_once('#').map_or(url, |(page, _)| page)
}

/// Applies one external `tab.updated` snapshot onto `tab`, normalizing blank URLs, detecting
/// `chrome-error://` failures, and guarding against pre-navigation `about:blank` completion.
pub(crate) fn apply_external_tab_update(
    tab: &mut TabEntry,
    url: Option<String>,
    title: Option<String>,
    status: Option<String>,
    discarded: bool,
    minimized: Option<bool>,
) {
    let normalized_url = url.map(|u| {
        if u.trim().is_empty() {
            "about:blank".to_owned()
        } else {
            u
        }
    });
    // The extension repeats url and status on every change (a new title too), so only a
    // transition means another document. A debugger that is detached while idle sends no
    // Page events, which makes this the only word on a navigation.
    let entered_loading = status.as_deref() == Some("loading") && tab.nav_phase != "loading";
    let new_address = normalized_url
        .as_deref()
        .is_some_and(|u| without_fragment(u) != without_fragment(&tab.url));
    if entered_loading || new_address {
        tab.invalidate_external_document();
        tab.load_fired = false;
        tab.external_nav_verified = false;
    }
    if let Some(url) = normalized_url {
        if !is_blank_url(&url) {
            tab.initial_requested_url = None;
        }
        tab.url = url;
    }
    if let Some(title) = title {
        tab.title = title;
    }
    if is_error_url(&tab.url) {
        tab.initial_requested_url = None;
        tab.nav_phase = "failed";
        tab.load_fired = true;
        tab.external_nav_verified = true;
        tab.paint_state.mark_unpainted();
    } else if let Some(status) = status {
        if tab.awaiting_initial_commit() {
            tab.nav_phase = "loading";
            tab.load_fired = false;
            tab.external_nav_verified = false;
        } else {
            match status.as_str() {
                "loading" => {
                    tab.nav_phase = "loading";
                    tab.load_fired = false;
                    tab.external_nav_verified = false;
                }
                "unloaded" => {
                    tab.nav_phase = "idle";
                    tab.load_fired = false;
                    tab.external_nav_verified = false;
                }
                "complete" => {
                    // Chrome's tabs API keeps the failed destination URL on error pages; never let
                    // a same-document `complete` update overwrite a CDP-confirmed `failed` state,
                    // and keep non-blank completions unverified until CDP confirms non-error.
                    if tab.nav_phase == "failed" && !entered_loading && !new_address {
                        tab.load_fired = true;
                        tab.external_nav_verified = true;
                    } else if tab.nav_phase == "loaded"
                        && tab.external_nav_verified
                        && !entered_loading
                        && !new_address
                    {
                        tab.load_fired = true;
                    } else {
                        tab.nav_phase = "loaded";
                        tab.load_fired = true;
                        tab.external_nav_verified = is_blank_url(&tab.url);
                    }
                }
                _ => {
                    if tab.nav_phase != "failed" {
                        tab.nav_phase = "loaded";
                    }
                }
            }
        }
    }
    tab.paint_state.update_external_flags(discarded, minimized);
    tab.changed.notify_waiters();
}

#[allow(dead_code)] // reason: wired by ChromeExtensionEngine in PR E4
pub(crate) fn handle_transport_event(browser: &Arc<Browser>, event: TransportEvent) {
    match event {
        TransportEvent::Cdp {
            target,
            method,
            params,
        } => {
            let resolved_session = match (&target.external_tab_id, &target.session_id) {
                (Some(ext_id), None) => {
                    let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                    state
                        .tabs
                        .values()
                        .find(|t| t.external_tab_id == Some(*ext_id))
                        .map(|t| t.session_id.clone())
                }
                (_, Some(sid)) => Some(sid.clone()),
                (None, None) => None,
            };
            super::handle_with_target(
                browser,
                CdpEvent::new(resolved_session, method, params),
                Some(&target),
            );
        }
        TransportEvent::Detached {
            external_tab_id,
            session_id,
            reason,
        } => {
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            let matched_tab_id = state
                .tabs
                .values()
                .find(|t| {
                    (external_tab_id.is_some() && t.external_tab_id == external_tab_id)
                        || session_id.as_deref().is_some_and(|sid| t.session_id == sid)
                })
                .map(|t| t.tab_id.clone());
            if let Some(tab_id) = matched_tab_id {
                match reason {
                    TransportDetachReason::CanceledByUser => {
                        if let Some(tab) = state.tabs.get_mut(&tab_id) {
                            tab.mark_user_in_control("canceled_by_user");
                        }
                    }
                    TransportDetachReason::ReplacedWithDevtools => {
                        if let Some(tab) = state.tabs.get_mut(&tab_id) {
                            tab.mark_devtools_open();
                        }
                    }
                    TransportDetachReason::TargetClosed => {
                        // Distinguish internal COOP/renderer swap detach from permanent TabRemoved.
                        if let Some(tab) = state.tabs.get_mut(&tab_id) {
                            tab.enter_reattaching(Instant::now() + COOP_REATTACH_WINDOW);
                        }
                    }
                    TransportDetachReason::TransportLost => {
                        state.drop_tab(&tab_id);
                    }
                }
            }
        }
        TransportEvent::HumanYield {
            external_tab_id,
            reason,
        } => {
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(tab) = state
                .tabs
                .values_mut()
                .find(|t| t.external_tab_id == Some(external_tab_id))
            {
                tab.mark_user_in_control(reason);
            }
        }
        TransportEvent::HumanResume { external_tab_id } => {
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(tab) = state
                .tabs
                .values_mut()
                .find(|t| t.external_tab_id == Some(external_tab_id))
            {
                tab.mark_human_resumed();
            }
        }
        TransportEvent::TabUpdated {
            external_tab_id,
            url,
            title,
            status,
            discarded,
            minimized,
        } => {
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(tab) = state
                .tabs
                .values_mut()
                .find(|t| t.external_tab_id == Some(external_tab_id))
            {
                apply_external_tab_update(tab, url, title, status, discarded, minimized);
            } else {
                state.record_pending_external_update(
                    external_tab_id,
                    url,
                    title,
                    status,
                    discarded,
                    minimized,
                );
            }
        }
        TransportEvent::TabRemoved { external_tab_id } => {
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            state.pending_external_updates.remove(&external_tab_id);
            let tab_id = state
                .tabs
                .values()
                .find(|t| t.external_tab_id == Some(external_tab_id))
                .map(|t| t.tab_id.clone());
            if let Some(tab_id) = tab_id {
                state.drop_tab(&tab_id);
            }
        }
        TransportEvent::EventsLost { missed } => {
            tracing::warn!(
                missed,
                "direct CDP: browser events were lost; every tab must be observed again"
            );
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            // A frame's document may have changed unseen; its last report would refuse the new one.
            state.frames.loader.clear();
            for tab in state
                .tabs
                .values_mut()
                .filter(|t| t.external_tab_id.is_some())
            {
                tab.invalidate_external_document();
                // The ends of open requests may be among them; networkIdle must not wait for those.
                tab.network.document_changed(None, Instant::now());
                tab.needs_fresh_observe = true;
                tab.must_look_again = true;
                tab.changed.notify_waiters();
            }
        }
        TransportEvent::DownloadObserved {
            external_tab_id,
            download_id,
            filename,
            state: download_state,
            mime,
            total_bytes,
        } => {
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(tab) = state
                .tabs
                .values_mut()
                .find(|t| external_tab_id.is_some() && t.external_tab_id == external_tab_id)
            {
                super::super::ops_download::observe_external(
                    tab,
                    &download_id,
                    &filename,
                    &download_state,
                    mime.as_deref(),
                    total_bytes,
                );
            }
        }
    }
}
