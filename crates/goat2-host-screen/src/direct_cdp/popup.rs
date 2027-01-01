//! Popup adoption (the retired Node helper's tabPopups.ts and tabManager.ts registerPopupPage): a page
//! opened by an agent tab (`window.open`, `target=_blank`) becomes the managed tab
//! `<rootOpener>:popup:<n>` of the same thread.
//!
//! The popup's target attaches paused (browser-level auto-attach with `waitForDebuggerOnStart`), in
//! its opener's browser context, so the context's SOCKS policy proxy already carries it. It is set up
//! exactly like an agent tab (Fetch interception first) and registered before it runs, so its first
//! request already meets the egress guard. A popup that cannot be adopted (unknown context, tab
//! limit, setup failure) gets interception and runs with every request failed (the guard knows no
//! tab for its session), then it is closed: closing a target that still waits for the debugger
//! never completes in chrome-headless-shell.

use super::browser::Browser;
use super::tab::PopupOf;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::time::Instant;

const POPUP_SUFFIX: &str = ":popup:";
const MAX_POPUP_URL_UNITS: usize = 2048;
/// How long adopting one popup may take.
const ADOPT_BUDGET: Duration = Duration::from_secs(10);

/// The top-level tab a popup belongs to: a popup opened by a popup counts against its root.
pub(crate) fn root_tab_id(tab_id: &str) -> &str {
    tab_id.find(POPUP_SUFFIX).map_or(tab_id, |at| &tab_id[..at])
}

/// A popup URL without credentials, query or fragment (OAuth codes, tokens, state), redacted;
/// empty past 2048 UTF-16 units or when it does not parse (tabPopups.ts scrubPopupUrl).
pub(crate) fn scrub_popup_url(raw: &str) -> String {
    if raw.is_empty() || raw.encode_utf16().count() > MAX_POPUP_URL_UNITS {
        return String::new();
    }
    match url::Url::parse(raw) {
        Ok(mut parsed) if matches!(parsed.scheme(), "http" | "https") => {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.set_query(None);
            parsed.set_fragment(None);
            super::redact::redact_url(parsed.as_str())
        }
        Ok(_) => super::redact::redact_url(raw.split(['?', '#']).next().unwrap_or("")),
        Err(_) => String::new(),
    }
}

impl Browser {
    /// Adopts the paused page `target_id` (attached as `session`) opened by `opener_target` in
    /// `context_id`, or runs it with every request failed and closes it.
    pub(crate) async fn adopt_popup(
        self: Arc<Self>,
        target_id: String,
        session: String,
        context_id: String,
        opener_target: Option<String>,
    ) {
        self.note_focus_disturbance(None);
        let deadline = Instant::now() + ADOPT_BUDGET;
        let planned = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            // Attached a second time (through its opener's session as well): adopted once.
            if state.adopting.contains_key(&target_id)
                || state.tabs.values().any(|t| t.target_id == target_id)
            {
                return;
            }
            let context = state.contexts.get(&context_id).cloned();
            context.and_then(|context| {
                let thread = context.thread_key.clone();
                let (per_thread, total) = state.tab_counts(&thread);
                let (max_per_thread, max_total) = self.tab_limits;
                if per_thread >= max_per_thread || total >= max_total {
                    return None;
                }
                // The slot is held from here until the popup is registered or discarded.
                state
                    .adopting
                    .insert(target_id.clone(), (thread.clone(), context_id.clone()));
                let opener = opener_target.as_deref().and_then(|opener| {
                    state
                        .tabs
                        .values()
                        .find(|t| t.target_id == opener && t.thread_key == thread)
                        .map(|t| root_tab_id(&t.tab_id).to_owned())
                });
                let tab_id = match &opener {
                    Some(root) => {
                        let seq = state.popup_seq.entry(root.clone()).or_insert(0);
                        *seq += 1;
                        format!("{root}{POPUP_SUFFIX}{seq}")
                    }
                    None => format!(
                        "tab-{}-{}",
                        self.tab_prefix,
                        self.next_tab.fetch_add(1, Ordering::Relaxed)
                    ),
                };
                Some((context, thread, tab_id, opener))
            })
        };
        let mut unregistered = None;
        if let Some((context, thread, tab_id, opener)) = planned {
            let popup = PopupOf {
                opener,
                adopted: false,
            };
            let adopted = self
                .setup_session(
                    &thread,
                    &context,
                    &target_id,
                    &session,
                    tab_id,
                    Some(popup),
                    deadline,
                )
                .await;
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .adopting
                .remove(&target_id);
            if adopted.is_ok() {
                return;
            }
            unregistered = Some(context);
        }
        self.discard_popup(&session, &target_id).await;
        // The page may have been the last thing its context was kept for.
        if let Some(context) = unregistered {
            self.release_context(&context, Instant::now() + ADOPT_BUDGET)
                .await;
        }
    }

    /// Lets a popup that was not adopted run with interception on (the guard fails every request
    /// of a session it has no tab for) and closes it.
    pub(crate) async fn discard_popup(&self, session: &str, target_id: &str) {
        let deadline = Instant::now() + ADOPT_BUDGET;
        let intercepted = self
            .call_session(
                Some(session),
                "Fetch.enable",
                json!({"patterns": [{"urlPattern": "*", "requestStage": "Request"}]}),
                deadline,
            )
            .await
            .is_ok();
        if intercepted {
            let _ = self
                .call_session(
                    Some(session),
                    "Runtime.runIfWaitingForDebugger",
                    json!({}),
                    deadline,
                )
                .await;
        }
        let _ = self
            .call_session(
                None,
                "Target.closeTarget",
                json!({"targetId": target_id}),
                deadline,
            )
            .await;
    }
}
