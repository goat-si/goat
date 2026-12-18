//! Browser-level CDP `Fetch` navigation fence (`srcdoc` and cross-process iframe SSRF protection).
//!
//! Attached lazily when the first fenced tab starts so sandboxed `srcdoc` frames and cross-process
//! iframes (OOPIFs) enforce the exact same URL/SSRF and `AgentPolicy` rules as top-level tabs,
//! without blocking tab initialization and while keeping per-tab `Fetch.enable` fallback intact.

use super::browser::{Browser, State};
use super::guard::{self, LoopbackGrants, PausedRequest};
use super::transport::CdpTarget;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

/// Maximum parent-frame hops walked when resolving an OOPIF or `srcdoc` frame's ancestor chain.
const MAX_FRAME_ANCESTOR_HOPS: usize = 64;
/// Bounded timeout for the background browser-level `Fetch.enable` command.
const FENCE_ARM_TIMEOUT: Duration = Duration::from_secs(5);

/// Lifecycle state of the browser-level CDP `Fetch` fence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FetchFenceState {
    Idle,
    Arming,
    Active,
    Fallback,
}

/// Coordinates lazy, non-blocking browser-level `Fetch.enable` installation.
#[derive(Debug)]
pub(crate) struct BrowserFetchFence {
    state: Mutex<FetchFenceState>,
}

impl Default for BrowserFetchFence {
    fn default() -> Self {
        Self {
            state: Mutex::new(FetchFenceState::Idle),
        }
    }
}

impl BrowserFetchFence {
    #[cfg(test)]
    pub(crate) fn state(&self) -> FetchFenceState {
        *self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_state(&self, next: FetchFenceState) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = next;
    }

    /// Lazily arms browser-level `Fetch.enable` in a background task on the first fenced tab start.
    ///
    /// Never blocks the caller's tab setup; if the transport rejects browser-root `Fetch.enable`
    /// (for example Chrome MV3 external tabs), records `Fallback` and leaves per-tab interception
    /// active.
    pub(crate) fn arm_if_needed(browser: &Arc<Browser>) {
        {
            let mut guard = browser
                .fetch_fence
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *guard != FetchFenceState::Idle {
                return;
            }
            *guard = FetchFenceState::Arming;
        }
        let browser = browser.clone();
        tokio::spawn(async move {
            let deadline = Instant::now() + FENCE_ARM_TIMEOUT;
            let res = browser
                .call_target(
                    &CdpTarget::browser(),
                    "Fetch.enable",
                    json!({
                        "patterns": [{
                            "urlPattern": "*",
                            "requestStage": "Request"
                        }]
                    }),
                    deadline,
                )
                .await;
            match res {
                Ok(_) => browser.fetch_fence.set_state(FetchFenceState::Active),
                Err(_) => browser.fetch_fence.set_state(FetchFenceState::Fallback),
            }
        });
    }
}

fn str_at<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer).and_then(Value::as_str)
}

/// Resolves `(owning_tab_id, is_main_frame, frame_url, parent_frame_url)` for a `frameId`
/// intercepted at the browser root (`session_id == None`).
fn resolve_browser_frame(
    state: &State,
    frame_id: Option<&str>,
) -> (Option<String>, bool, Option<String>, Option<String>) {
    let Some(fid) = frame_id.filter(|s| !s.is_empty()) else {
        return (None, false, None, None);
    };
    let frame_url = state.frames.url.get(fid).cloned();
    let parent_url = state.frames.parent_url(fid).map(str::to_owned);

    if let Some(tab) = state.tabs.values().find(|t| t.main_frame_id == fid) {
        return (Some(tab.tab_id.clone()), true, frame_url, parent_url);
    }

    // Walk up the frame ancestor chain (bounded) to find the owning tab for nested OOPIFs/srcdoc.
    let mut cur = fid;
    for _ in 0..MAX_FRAME_ANCESTOR_HOPS {
        if let Some(tab) = state
            .tabs
            .values()
            .find(|t| t.main_frame_id == cur || t.frame_sessions.contains_key(cur))
        {
            return (Some(tab.tab_id.clone()), false, frame_url, parent_url);
        }
        let Some(parent) = state.frames.parent.get(cur).map(String::as_str) else {
            break;
        };
        if parent == cur {
            break;
        }
        cur = parent;
    }

    (None, false, frame_url, parent_url)
}

/// Evaluates a browser-level `Fetch.requestPaused` event (`session_id == None`) against the exact
/// same URL/SSRF, redirect-hop, loopback-grant, and `AgentPolicy` rules as top-level tabs.
///
/// Fails closed on malformed events, private/metadata IPs, blocked hosts, `file://`/`chrome://`
/// schemes, and loopback requests from `srcdoc`, OOPIFs, or untracked frames.
pub(crate) fn evaluate_browser_paused(browser: &Browser, params: &Value) -> bool {
    let (Some(request_id), Some(url)) =
        (str_at(params, "/requestId"), str_at(params, "/request/url"))
    else {
        return false;
    };
    let frame_id = str_at(params, "/frameId");
    let is_document = str_at(params, "/resourceType") == Some("Document");

    let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    let previous = str_at(params, "/redirectedRequestId")
        .and_then(|id| state.hops.get(id))
        .cloned();
    let (owning_tab, is_main_frame, frame_url, parent_url) =
        resolve_browser_frame(&state, frame_id);

    // Sandboxed `about:srcdoc` frames must never inherit loopback access from a parent URL.
    let is_srcdoc = frame_url
        .as_deref()
        .is_some_and(|u| u.eq_ignore_ascii_case("about:srcdoc"));
    let effective_parent = if is_srcdoc {
        Some("about:srcdoc")
    } else {
        parent_url.as_deref()
    };

    let grants = owning_tab
        .as_deref()
        .and_then(|tid| state.tabs.get(tid))
        .map(|t| t.context.grants.clone())
        .unwrap_or_else(LoopbackGrants::default);

    let paused = PausedRequest {
        url,
        is_document,
        is_main_frame,
        frame_url: frame_url.as_deref(),
        parent_frame_url: effective_parent,
        previous_hop: previous.as_deref(),
    };
    let allowed = guard::allow_paused(&paused, &(browser.policy)(), browser.egress, &grants);
    state.remember_hop(request_id, url);
    allowed
}
