//! route and unroute: what a tab does with matching requests until the cell ends.
//!
//! The egress guard ([super::events], [super::fetch_fence]) decides first and a route only changes the
//! answer to a request the guard already allowed, so a route never opens a way past it. On a headless
//! tab interception is always on for every request; a route never narrows or stops it. An attached
//! Chrome tab has no interception of its own: its patterns are switched on with the first route and off
//! with the last.
//!
//! Fail-open: a request a route holds always goes on. A person taking the tab, the end of the tab,
//! `unroute` and the deadline all drop the routes and release what they hold at once, and an answer the
//! browser refuses is followed by a plain continue. Requests to, or from, a sign-in or payment host are
//! never touched.

use super::browser::{Browser, SessionRole, State};
use super::outcome::{dispatched_ok, refused};
use super::tab::{Controller, TabEntry, TabHandle};
use super::transport::CdpTarget;
use base64::Engine as _;
use goat2_contracts::screen_relay::{
    ScreenTabRouteAction, ScreenTabRouteErrorReason, ScreenTabRoutePattern, ScreenTabRouteSpec,
};
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

pub(crate) const MAX_ROUTES: usize = 32;
/// Requests one tab may hold at a time; more go on at once.
const MAX_HELD: usize = 256;
/// A route never outlives this, whatever deadline its cell has.
const MAX_LIFETIME: Duration = Duration::from_secs(600);
/// How long after the cell's deadline the routes go when the end-of-cell `unroute` was lost.
const DEADLINE_GRACE: Duration = Duration::from_secs(1);
const ANSWER_BUDGET: Duration = Duration::from_secs(10);
/// Switching an attached tab's interception; shorter than the end of a cell waits for its `unroute`.
const SWITCH_BUDGET: Duration = Duration::from_secs(2);
/// Longer URLs are never matched.
const MAX_URL_BYTES: usize = 65_536;

/// A url glob with the browser's own urlPattern rules: `*` spans anything, `?` is one character and a
/// backslash takes the next character literally.
#[derive(Clone, Debug)]
struct RouteGlob(Vec<GlobPart>);

#[derive(Clone, Copy, Debug, PartialEq)]
enum GlobPart {
    Any,
    One,
    Char(char),
}

impl RouteGlob {
    fn new(pattern: &str) -> Self {
        let mut parts = Vec::new();
        let mut chars = pattern.chars();
        while let Some(c) = chars.next() {
            parts.push(match c {
                '*' => GlobPart::Any,
                '?' => GlobPart::One,
                '\\' => GlobPart::Char(chars.next().unwrap_or('\\')),
                other => GlobPart::Char(other),
            });
        }
        Self(parts)
    }

    fn matches(&self, url: &str) -> bool {
        if url.len() > MAX_URL_BYTES {
            return false;
        }
        let url: Vec<char> = url.chars().collect();
        let (mut at, mut part, mut retry) = (0, 0, None);
        while at < url.len() {
            match self.0.get(part) {
                Some(GlobPart::Any) => {
                    retry = Some((part + 1, at));
                    part += 1;
                    continue;
                }
                Some(GlobPart::One) => {
                    at += 1;
                    part += 1;
                    continue;
                }
                Some(GlobPart::Char(c)) if *c == url[at] => {
                    at += 1;
                    part += 1;
                    continue;
                }
                _ => {}
            }
            // Let the last `*` take one more character and try again after it.
            let Some((after, from)) = retry else {
                return false;
            };
            retry = Some((after, from + 1));
            part = after;
            at = from + 1;
        }
        self.0[part..].iter().all(|p| *p == GlobPart::Any)
    }
}

struct ActiveRoute {
    pattern: String,
    glob: RouteGlob,
    action: ScreenTabRouteAction,
    /// Matches left; None for no limit.
    left: Option<u16>,
}

/// The routes of one tab. Dropping it (the tab is gone) releases every held request.
pub(crate) struct TabRoutes {
    routes: Vec<ActiveRoute>,
    held: usize,
    /// Changes when every held request must go on.
    release: watch::Sender<u64>,
    expires: Option<Instant>,
    /// An attached Chrome tab intercepts for its routes (a headless tab always does, for the guard).
    intercepting: bool,
    /// One switch of an attached tab's interception at a time, so an older "off" never lands on a new route.
    switching: Arc<tokio::sync::Mutex<()>>,
}

impl Default for TabRoutes {
    fn default() -> Self {
        Self {
            routes: Vec::new(),
            held: 0,
            release: watch::Sender::new(0),
            expires: None,
            intercepting: false,
            switching: Arc::default(),
        }
    }
}

impl TabRoutes {
    pub(crate) fn len(&self) -> usize {
        self.routes.len()
    }

    /// Drops every route and lets every held request go on.
    pub(crate) fn clear(&mut self) {
        self.routes.clear();
        self.expires = None;
        self.release.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// The tab still intercepts and no route needs it.
    fn is_leftover(&self) -> bool {
        self.intercepting && self.routes.is_empty() && self.held == 0
    }

    /// The debugger session is gone, and its interception with it.
    pub(crate) fn session_ended(&mut self) {
        self.clear();
        self.intercepting = false;
    }

    fn add(&mut self, spec: ScreenTabRouteSpec, expires: Instant) {
        self.routes.push(ActiveRoute {
            glob: RouteGlob::new(spec.pattern.as_str()),
            pattern: spec.pattern.as_str().to_owned(),
            action: spec.action,
            left: spec.times.map(|n| n.get()),
        });
        self.expires = Some(expires);
    }

    /// The newest route matching `url`, counted as used.
    fn take_match(&mut self, url: &str) -> Option<ScreenTabRouteAction> {
        let at = self.routes.iter().rposition(|r| r.glob.matches(url))?;
        let route = &mut self.routes[at];
        let action = route.action.clone();
        if let Some(left) = &mut route.left {
            *left = left.saturating_sub(1);
            if *left == 0 {
                self.routes.remove(at);
            }
        }
        Some(action)
    }

    /// The patterns an attached Chrome tab intercepts.
    fn patterns(&self) -> Value {
        self.routes
            .iter()
            .map(|r| json!({"urlPattern": r.pattern, "requestStage": "Request"}))
            .collect()
    }
}

/// Whether a URL's host is a sign-in or payment host or a parent domain of one. A URL without a
/// readable host counts as one.
fn is_untouchable(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .is_none_or(|host| {
            goat2_host_secrets::blocked_hosts::evaluate_passkey_rp_id(&host).is_blocked()
        })
}

/// A page that is a sign-in or payment page. Pages without a host (about:blank, srcdoc) are judged by
/// the page around them.
fn is_untouchable_page(url: &str) -> bool {
    url.starts_with("http") && is_untouchable(url)
}

/// What a route decided for one paused request.
pub(crate) struct Matched {
    action: ScreenTabRouteAction,
    tab_id: String,
    release: watch::Receiver<u64>,
}

/// The tab a session's requests are routed for, and whether the session is a frame's of its own.
fn routed_tab<'a>(state: &'a mut State, session: &str) -> Option<(&'a mut TabEntry, bool)> {
    let (tab, is_frame) = match state.sessions.get(session)? {
        SessionRole::Tab(tab) => (tab.clone(), false),
        // A frame of another process under the tab; workers are never routed.
        SessionRole::Child {
            tab: Some(tab),
            worker_url: None,
            ..
        } => (tab.clone(), true),
        SessionRole::Child { .. } => return None,
    };
    Some((state.tabs.get_mut(&tab)?, is_frame))
}

/// The route for a request the guard allowed, or None when it goes on untouched. Only requests paused
/// on the tab's own sessions are asked: the browser-level fence sees them a second time.
pub(crate) fn claim(browser: &Browser, session: &str, params: &Value) -> Option<Matched> {
    let url = params.pointer("/request/url")?.as_str()?;
    let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    let frame_url = params["frameId"]
        .as_str()
        .and_then(|f| state.frames.url.get(f).cloned());
    let (tab, is_frame) = routed_tab(&mut state, session)?;
    if tab.routes.routes.is_empty() {
        return None;
    }
    if tab.live.active || tab.controller == Controller::Human {
        tab.routes.clear();
        return None;
    }
    if tab.routes.held >= MAX_HELD
        || is_untouchable(url)
        || is_untouchable_page(&tab.url)
        || frame_url.as_deref().is_some_and(is_untouchable_page)
        // A frame of another site that nothing is known about may be a sign-in frame.
        || (is_frame && frame_url.is_none() && tab.external_tab_id.is_some())
    {
        return None;
    }
    let action = tab.routes.take_match(url)?;
    let release = tab.routes.release.subscribe();
    if matches!(action, ScreenTabRouteAction::Delay { .. }) {
        tab.routes.held += 1;
    }
    Some(Matched {
        action,
        tab_id: tab.tab_id.clone(),
        release,
    })
}

/// The browser's name of a contract error reason (`timed_out` is `TimedOut`).
fn error_reason(reason: Option<ScreenTabRouteErrorReason>) -> String {
    let wire = reason
        .and_then(|r| serde_json::to_value(r).ok())
        .and_then(|r| r.as_str().map(str::to_owned))
        .unwrap_or_else(|| "failed".to_owned());
    wire.split('_')
        .map(|word| {
            let (first, rest) = word.split_at(word.len().min(1));
            format!("{}{rest}", first.to_ascii_uppercase())
        })
        .collect()
}

/// The request's headers after a continue route: removals first, then set headers replace any header of
/// the same name.
fn merged_headers(original: &Value, set: &[(String, String)], remove: &[String]) -> Vec<Value> {
    let replaced = |name: &str| {
        remove.iter().any(|r| r.eq_ignore_ascii_case(name))
            || set.iter().any(|(s, _)| s.eq_ignore_ascii_case(name))
    };
    let kept = original
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| !replaced(name))
        .filter_map(|(name, value)| Some(json!({"name": name, "value": value.as_str()?})));
    let added = set
        .iter()
        .map(|(name, value)| json!({"name": name, "value": value}));
    kept.chain(added).collect()
}

/// The command that carries out `action` on the paused request; None for a plain continue.
fn command(action: &ScreenTabRouteAction, params: &Value) -> Option<(&'static str, Value)> {
    let id = &params["requestId"];
    match action {
        ScreenTabRouteAction::Abort { error_reason: why } => Some((
            "Fetch.failRequest",
            json!({"requestId": id, "errorReason": error_reason(*why)}),
        )),
        ScreenTabRouteAction::Fulfill {
            status,
            headers,
            body,
            content_type,
        } => {
            let mut answer: Vec<Value> = headers
                .iter()
                .flatten()
                .map(|h| json!({"name": h.name.as_str(), "value": h.value.as_str()}))
                .collect();
            let typed = headers
                .iter()
                .flatten()
                .any(|h| h.name.as_str().eq_ignore_ascii_case("content-type"));
            if let Some(content_type) = content_type
                && !typed
            {
                answer.push(json!({"name": "Content-Type", "value": content_type.as_str()}));
            }
            let mut out = json!({
                "requestId": id,
                "responseCode": status.get(),
                "responseHeaders": answer,
            });
            if let Some(body) = body {
                out["body"] =
                    json!(base64::engine::general_purpose::STANDARD.encode(body.as_str()));
            }
            Some(("Fetch.fulfillRequest", out))
        }
        ScreenTabRouteAction::Continue {
            set_headers,
            remove_headers,
        } => {
            let set: Vec<(String, String)> = set_headers
                .iter()
                .flatten()
                .map(|h| (h.name.as_str().to_owned(), h.value.as_str().to_owned()))
                .collect();
            let remove: Vec<String> = remove_headers
                .iter()
                .flatten()
                .map(|n| n.as_str().to_owned())
                .collect();
            if set.is_empty() && remove.is_empty() {
                return None;
            }
            let headers = merged_headers(&params["request"]["headers"], &set, &remove);
            Some((
                "Fetch.continueRequest",
                json!({"requestId": id, "headers": headers}),
            ))
        }
        ScreenTabRouteAction::Delay { .. } => None,
    }
}

/// Answers a paused request the way its route says. `still_allowed` asks the egress guard again after a
/// delay: the page, its policy or its grants may have changed meanwhile.
pub(crate) async fn answer(
    browser: &Browser,
    target: &CdpTarget,
    params: &Value,
    mut matched: Matched,
    still_allowed: impl Fn() -> bool,
) {
    let send = |method: &'static str, params: Value| async move {
        browser
            .call_target(target, method, params, Instant::now() + ANSWER_BUDGET)
            .await
    };
    let id = &params["requestId"];
    if let ScreenTabRouteAction::Delay { ms } = &matched.action {
        let delay = Duration::from_millis(u64::from(ms.get()));
        // Ends early when the routes are cleared, and when the tab (the sender) is gone.
        let _ = tokio::time::timeout(delay, matched.release.changed()).await;
        browser.with_tab(&matched.tab_id, |t| {
            t.routes.held = t.routes.held.saturating_sub(1);
        });
        if !still_allowed() {
            let _ = send(
                "Fetch.failRequest",
                json!({"requestId": id, "errorReason": "BlockedByClient"}),
            )
            .await;
            stop_if_unused(browser, &matched.tab_id, target).await;
            return;
        }
    }
    if let Some((method, command)) = command(&matched.action, params)
        && send(method, command).await.is_ok()
    {
        // The route's own answer reached the browser.
    } else {
        // A plain continue, or the route's answer failed. When it did arrive after all, or the page
        // dropped the request, this one finds nothing.
        let _ = send("Fetch.continueRequest", json!({"requestId": id})).await;
    }
    // Its last use may have taken the tab's last route.
    stop_if_unused(browser, &matched.tab_id, target).await;
}

/// Ends an attached Chrome tab's interception once no route needs it. Headless tabs keep the guard's.
/// False when the browser did not answer in time: the next request that pauses asks again.
pub(crate) async fn stop_if_unused(browser: &Browser, tab_id: &str, target: &CdpTarget) -> bool {
    let until = Instant::now() + SWITCH_BUDGET;
    let Some(Some(switching)) = browser.with_tab(tab_id, |t| {
        t.routes.is_leftover().then(|| t.routes.switching.clone())
    }) else {
        return true;
    };
    let Ok(_switching) = tokio::time::timeout_at(until, switching.lock()).await else {
        return false;
    };
    stop_locked(browser, tab_id, target.external_tab_id, until).await
}

/// The caller holds the tab's `switching` lock.
async fn stop_locked(
    browser: &Browser,
    tab_id: &str,
    external: Option<i64>,
    until: Instant,
) -> bool {
    if browser.with_tab(tab_id, |t| t.routes.is_leftover()) != Some(true) {
        return true;
    }
    // Interception belongs to the page's own session, whichever frame's request was the last.
    let page = CdpTarget {
        external_tab_id: external,
        session_id: None,
    };
    let stopped = browser
        .call_target(&page, "Fetch.disable", json!({}), until)
        .await
        .is_ok();
    if stopped {
        browser.with_tab(tab_id, |t| t.routes.intercepting = false);
    }
    stopped
}

/// After a request went on untouched: it may have paused only because the last switch-off was lost.
pub(crate) async fn stop_leftover(browser: &Browser, session: &str, target: &CdpTarget) {
    let tab_id = {
        let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        routed_tab(&mut state, session)
            .filter(|(tab, _)| tab.routes.is_leftover())
            .map(|(tab, _)| tab.tab_id.clone())
    };
    if let Some(tab_id) = tab_id {
        stop_if_unused(browser, &tab_id, target).await;
    }
}

/// The same for callers that must not wait for the browser.
pub(crate) fn stop_if_unused_soon(handle: &TabHandle) {
    if handle.external_tab_id.is_none() {
        return;
    }
    let (browser, tab_id) = (handle.browser.clone(), handle.tab_id.clone());
    let target = handle.target();
    tokio::spawn(async move { stop_if_unused(&browser, &tab_id, &target).await });
}

/// Makes an attached Chrome tab intercept exactly what its routes need now.
async fn settle(handle: &TabHandle) -> bool {
    let until = Instant::now() + SWITCH_BUDGET;
    let Some(switching) = handle.with_tab(|t| t.routes.switching.clone()) else {
        return true;
    };
    let Ok(_switching) = tokio::time::timeout_at(until, switching.lock()).await else {
        return false;
    };
    let patterns = handle.with_tab(|t| {
        (t.routes.len() > 0).then(|| {
            t.routes.intercepting = true;
            t.routes.patterns()
        })
    });
    match patterns.flatten() {
        Some(patterns) => handle
            .cdp_until("Fetch.enable", json!({"patterns": patterns}), until)
            .await
            .is_ok(),
        None => {
            stop_locked(
                &handle.browser,
                &handle.tab_id,
                handle.external_tab_id,
                until,
            )
            .await
        }
    }
}

/// Switches interception on for the tab's routes. Headless tabs keep the guard's own pattern.
async fn arm(handle: &TabHandle, patterns: Value) -> Result<(), Value> {
    let patterns = match handle.external_tab_id {
        Some(_) => patterns,
        None => json!([{"urlPattern": "*", "requestStage": "Request"}]),
    };
    handle
        .cdp("Fetch.enable", json!({"patterns": patterns}))
        .await
        .map(|_| ())
        .map_err(|error| match error {
            super::tab::OpError::Expired => refused("expired"),
            super::tab::OpError::Closed => refused("disconnected"),
            super::tab::OpError::Failed => refused("unavailable"),
        })
}

/// Before an action on an attached Chrome tab: its requests are recorded, and its routes still hold. The
/// extension may have detached and attached again since, which drops both without a word. Best effort:
/// the action itself reports a tab that cannot be reached.
pub(crate) async fn prepare_attached(handle: &TabHandle, op: &str) {
    // An open dialog pauses the page: nothing may hold up its answer.
    let dialog = handle.with_tab(|t| t.dialog.is_some()) != Some(false);
    if handle.external_tab_id.is_none() || dialog || op == "dialog" {
        return;
    }
    if op == "unroute" {
        // The end of a cell waits only shortly for it.
        return;
    }
    if matches!(op, "navigate" | "history" | "reload") {
        // A hung page never answers, and the extension keeps a tab's commands in order: leaving the page
        // comes first, and the next one is recorded as soon as it is there.
        handle.with_tab(|t| t.network.want_at_next_document());
    } else {
        let _ = super::ops_network::ensure_recording(handle, SWITCH_BUDGET).await;
    }
    if op != "route" {
        settle(handle).await;
    }
}

/// Drops the tab's routes at `expires`, unless a later route moved the date.
fn drop_at(handle: &TabHandle, expires: Instant) {
    let browser = Arc::downgrade(&handle.browser);
    let tab_id = handle.tab_id.clone();
    let target = handle.target();
    tokio::spawn(async move {
        tokio::time::sleep_until(expires).await;
        let Some(browser) = browser.upgrade() else {
            return;
        };
        browser.with_tab(&tab_id, |t| {
            if t.routes.expires == Some(expires) {
                t.routes.clear();
            }
        });
        stop_if_unused(&browser, &tab_id, &target).await;
    });
}

/// Adds a route; the newest one wins.
pub(crate) async fn route(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let spec = request
        .get("route")
        .cloned()
        .and_then(|raw| serde_json::from_value::<ScreenTabRouteSpec>(raw).ok());
    let Some(spec) = spec else {
        return refused("params_not_allowed");
    };
    if crate::screen::route_host_blocked(spec.pattern.as_str()) {
        return refused("blocked_host");
    }
    let Some((switching, page)) = handle.with_tab(|t| (t.routes.switching.clone(), t.url.clone()))
    else {
        return refused("tab_closed");
    };
    // Interception puts an attached Chrome page under the egress guard: a page the guard would not open
    // (a private address) would lose its own requests.
    let attached = super::egress::EgressOptions {
        allow_loopback: true,
    };
    if handle.external_tab_id.is_some()
        && !super::egress::is_allowed_navigation_url(&page, attached)
    {
        return refused("blocked_host");
    }
    let _switching = switching.lock().await;
    let Some((count, patterns)) = handle.with_tab(|t| (t.routes.len(), t.routes.patterns())) else {
        return refused("tab_closed");
    };
    if count >= MAX_ROUTES {
        return refused("route_limit");
    }
    let mut patterns = patterns;
    if let Some(list) = patterns.as_array_mut() {
        list.push(json!({"urlPattern": spec.pattern.as_str(), "requestStage": "Request"}));
    }
    handle.with_tab(|t| t.routes.intercepting = t.external_tab_id.is_some());
    if let Err(refusal) = arm(handle, patterns).await {
        // The browser may have switched it on all the same.
        stop_if_unused_soon(handle);
        return refusal;
    }
    let expires = (handle.deadline + DEADLINE_GRACE).min(Instant::now() + MAX_LIFETIME);
    let added = handle.with_tab(|t| {
        let yielded = t.live.active
            || t.controller == Controller::Human
            || matches!(
                t.lifecycle_state,
                super::tab::TabLifecycleState::UserInControl { .. }
                    | super::tab::TabLifecycleState::DevtoolsOpen
            );
        (!yielded).then(|| {
            t.routes.add(spec, expires);
            t.routes.len()
        })
    });
    match added {
        None => refused("tab_closed"),
        Some(None) => {
            stop_if_unused_soon(handle);
            refused("user_in_control")
        }
        Some(Some(count)) => {
            drop_at(handle, expires);
            dispatched_ok(&handle.request_id, Some(json!({"routes": count})))
        }
    }
}

/// Removes the routes with one pattern, or every route; held requests go on when none is left.
pub(crate) async fn unroute(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let pattern = match request.get("pattern") {
        None => None,
        Some(raw) => match raw.as_str().and_then(ScreenTabRoutePattern::new) {
            Some(pattern) => Some(pattern),
            None => return refused("params_not_allowed"),
        },
    };
    let Some(count) = handle.with_tab(|t| {
        if let Some(pattern) = &pattern {
            t.routes.routes.retain(|r| r.pattern != pattern.as_str());
        }
        if pattern.is_none() || t.routes.len() == 0 {
            t.routes.clear();
        }
        t.routes.len()
    }) else {
        return refused("tab_closed");
    };
    let mut value = json!({"routes": count});
    // An attached tab stops intercepting what no route needs. The routes are gone either way, and a
    // request that still pauses goes on.
    if handle.external_tab_id.is_some() && !settle(handle).await {
        value["clearPending"] = json!(true);
    }
    dispatched_ok(&handle.request_id, Some(value))
}

#[cfg(test)]
#[path = "ops_routes_tests.rs"]
mod tests;
