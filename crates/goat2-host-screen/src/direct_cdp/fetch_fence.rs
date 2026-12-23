//! Browser-level CDP `Fetch` navigation fence (`srcdoc` and cross-process iframe SSRF protection).
//!
//! Attached lazily when the first fenced tab starts so sandboxed `srcdoc` frames and cross-process
//! iframes (OOPIFs) enforce the exact same URL/SSRF and `AgentPolicy` rules as top-level tabs,
//! without blocking tab initialization and while keeping per-tab `Fetch.enable` fallback intact.

use super::browser::{Browser, State};
use super::egress;
use super::guard::{self, PausedRequest};
use super::transport::{CdpError, CdpTarget};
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
    /// Never blocks the caller's tab setup. Transitions to `Fallback` only when the transport
    /// explicitly rejects browser-root `Fetch.enable` (`CdpError::Protocol`), keeping per-tab
    /// interception active; transient timeouts reset to `Idle` so the next tab can retry.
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
                Err(CdpError::Protocol { .. }) => {
                    browser.fetch_fence.set_state(FetchFenceState::Fallback);
                }
                Err(CdpError::Timeout | CdpError::Closed | CdpError::Connect) => {
                    browser.fetch_fence.set_state(FetchFenceState::Idle);
                }
            }
        });
    }
}

fn str_at<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer).and_then(Value::as_str)
}

pub(crate) fn is_explicit_loopback_http_url(raw: &str) -> bool {
    url::Url::parse(raw).ok().is_some_and(|parsed| {
        matches!(parsed.scheme(), "http" | "https")
            && parsed
                .host_str()
                .is_some_and(egress::is_explicit_loopback_host)
    })
}

/// Computes the effective initiator parent URL for a child-frame `Document` navigation, shared by
/// both browser-level (`fetch_fence.rs`) and per-tab fallback (`events.rs`) guards.
///
/// Prevents a cross-origin OOPIF, `about:srcdoc`, `data:`, `blob:`, or `about:blank` child frame
/// embedded inside a loopback parent from inheriting loopback privilege when navigating itself.
pub(crate) fn effective_child_document_parent<'a>(
    is_main_frame: bool,
    is_document: bool,
    frame_url: Option<&'a str>,
    parent_url: Option<&'a str>,
) -> Option<&'a str> {
    if !is_main_frame
        && is_document
        && let Some(current) = frame_url
        && !is_explicit_loopback_http_url(current)
    {
        return Some(current);
    }
    parent_url
}

/// Resolves `(owning_tab_id, is_main_frame, frame_url, parent_frame_url)` for a `frameId`
/// intercepted at the browser root (`session_id == None`).
pub(crate) fn resolve_browser_frame(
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
/// Fails closed on malformed events, untracked/foreign frames (`owning_tab == None`), private or
/// metadata IPs, blocked hosts, `file://`/`chrome://` schemes, and loopback escalations from
/// `srcdoc`, `data:`, or cross-origin OOPIFs.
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

    // Untracked or foreign frames (including discarded popups or absent frameId) fail closed.
    let Some(context) = owning_tab
        .as_deref()
        .and_then(|tid| state.tabs.get(tid))
        .map(|t| t.context.clone())
    else {
        state.remember_hop(request_id, url);
        return false;
    };

    let effective_parent = effective_child_document_parent(
        is_main_frame,
        is_document,
        frame_url.as_deref(),
        parent_url.as_deref(),
    );

    let paused = PausedRequest {
        url,
        is_document,
        is_main_frame,
        frame_url: frame_url.as_deref(),
        parent_frame_url: effective_parent,
        previous_hop: previous.as_deref(),
    };
    let allowed = guard::allow_paused(
        &paused,
        &(browser.policy)(),
        browser.egress,
        &context.grants,
    );
    state.remember_hop(request_id, url);
    allowed
}
