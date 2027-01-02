//! What the broker lets through to an attached Chrome tab: methods by name, page scripts by reference,
//! Layer 3 host bridge-scope & self-origin verification, and events of origins the person still grants.
//! The extension checks the same names again, plus Layer 1 origin policy and Layer 2 DOM markers
//! (`apps/chrome-extension/src/{urlGuard.ts,cdpAllowlist.ts,debuggerCommandExec.ts}`).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use sha2::{Digest as _, Sha256};
use url::Url;

use super::*;
use crate::direct_cdp::{egress, scripts};

#[path = "broker_scope.rs"]
mod scope;
use scope::{
    BRIDGE_SCOPES, MAX_CUSTOM_SELF_ORIGINS, check_bridge_url_with_custom,
    extract_embedded_origin_hint, frame_tree_has_blocked_url, is_bootstrap_or_cleanup_method,
    is_lifecycle_event, matches_custom_self_origins, normalize_bridge_origin,
    scan_cdp_params_for_blocked_url, snapshot_custom_self_origins, verified_bridge_url,
};

/// Negotiated when the extension holds its own copies of the page scripts.
const SCRIPT_CATALOG: &str = "script_catalog";
/// The extension has no copy with that id and hash. Nothing was sent.
const NO_SCRIPT: &str = "NO_SCRIPT";

static METHODS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../packages/browser-core/src/shared/attachedCdpMethods.json"
    ))
    .unwrap_or_default()
});

/// Ids of packages/browser-core/src/scriptCatalog.ts for the scripts the host calls.
const SCRIPTS: &[(&str, &str)] = &[
    ("center_by_id", scripts::CENTER_BY_ID_FN),
    ("challenge_probe", scripts::CHALLENGE_PROBE_FN),
    ("clear_session_storage", scripts::CLEAR_SESSION_FN),
    ("collect_redaction", scripts::COLLECT_REDACTION_FN),
    ("dom_settle", scripts::DOM_SETTLE_FN),
    ("file_input_by_id", scripts::FILE_INPUT_BY_ID_FN),
    ("fill_fields", scripts::FILL_FIELDS_FN),
    ("filled_input_watcher", scripts::FILLED_INPUT_WATCHER_FN),
    ("match_value_by_id", scripts::MATCH_VALUE_BY_ID_FN),
    ("observe", scripts::OBSERVE_FN),
    ("page_wait", scripts::PAGE_WAIT_FN),
    ("page_witness", scripts::PAGE_WITNESS_FN),
    ("paste_virtual", scripts::PASTE_VIRTUAL_FN),
    ("print_text", scripts::PRINT_TEXT_FN),
    ("query_selector", scripts::QUERY_SELECTOR_FN),
    ("replace_field", scripts::REPLACE_FIELD_FN),
    ("select_option_by_id", scripts::SELECT_OPTION_BY_ID_FN),
    ("select_text_by_id", scripts::SELECT_TEXT_BY_ID_FN),
    ("sensitive_history", scripts::HISTORY_FN),
    ("sensitive_history_read", scripts::HISTORY_READ_FN),
    ("sensitive_values", scripts::SENSITIVE_VALUES_FN),
    ("set_value_by_id", scripts::SET_VALUE_BY_ID_FN),
    ("settle_target", scripts::SETTLE_TARGET_FN),
    ("site_probe", scripts::SITE_PROBE_FN),
    ("tab_fetch", scripts::TAB_FETCH_FN),
];

static HASHES: LazyLock<Vec<String>> = LazyLock::new(|| {
    let hash = |(_, text): &(&str, &str)| format!("{:x}", Sha256::digest(text));
    SCRIPTS.iter().map(hash).collect()
});

/// Refuses a method that is not on the shared list, before anything is sent.
pub(super) fn check_method(method: &str) -> Result<(), ChromeBridgeError> {
    if METHODS.contains(method) {
        return Ok(());
    }
    Err(ChromeBridgeError::Remote {
        code: "restricted_cdp_method".to_owned(),
        cdp_code: None,
        message: format!(
            "CDP method \"{method}\" is blocked by the host's list for attached tabs."
        ),
        nothing_sent: true,
        next_step: None,
    })
}

/// The id and hash of a catalogued page script this command runs.
fn named_script(method: &str, params: &Value) -> Option<(&'static str, &'static str)> {
    if method != "Runtime.callFunctionOn" {
        return None;
    }
    let text = params.get("functionDeclaration")?.as_str()?;
    let at = SCRIPTS.iter().position(|(_, script)| *script == text)?;
    Some((SCRIPTS[at].0, HASHES[at].as_str()))
}

/// Names the script in a cdp.call frame and leaves its text out.
pub(super) fn name_script(frame: &mut Value, method: &str) {
    if let Some((id, sha256)) = named_script(method, &frame["params"]) {
        if let Some(params) = frame["params"].as_object_mut() {
            params.remove("functionDeclaration");
        }
        frame["scriptId"] = json!(id);
        frame["scriptSha256"] = json!(sha256);
    }
}

fn bridge_scope_error(code: &str, message: String, nothing_sent: bool) -> ChromeBridgeError {
    ChromeBridgeError::Remote {
        code: code.to_owned(),
        cdp_code: None,
        message,
        nothing_sent,
        next_step: None,
    }
}

fn ingest_bootstrap_response(
    inner: &BrokerInner,
    profile_key: &str,
    tab_id: i64,
    session_id: Option<&str>,
    method: &str,
    value: &Value,
) {
    let is_top_level = session_id.is_none();
    if method == "Page.getFrameTree" {
        let tree = &value["frameTree"];
        let root_url = verified_bridge_url(tree["frame"]["url"].as_str());
        let root_id = tree["frame"]["id"]
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        if let Ok(mut reg) = BRIDGE_SCOPES.lock() {
            let state = reg.entry_mut(&inner.epoch);
            let tainted = frame_tree_has_blocked_url(&state.custom_self_origins, tree, 0);
            let scope = state
                .tab_scopes
                .entry((profile_key.to_owned(), tab_id))
                .or_default();
            // Only verified top-level Page.getFrameTree replies may seed or update parent identity.
            if is_top_level {
                if let Some(id) = root_id {
                    scope.main_frame_id = Some(id.to_owned());
                }
                if let Some(url) = root_url {
                    scope.main_url = Some(url.to_owned());
                    scope.main_origin = normalize_bridge_origin(url);
                }
            }
            if tainted {
                scope.self_origin_tainted = true;
            }
        }
    } else if method == "Target.getTargetInfo"
        && let Some(raw_url) = value["targetInfo"]["url"].as_str()
        && let Ok(mut reg) = BRIDGE_SCOPES.lock()
    {
        let state = reg.entry_mut(&inner.epoch);
        let blocked = check_bridge_url_with_custom(&state.custom_self_origins, raw_url).is_some();
        let is_page = value["targetInfo"]["type"].as_str() == Some("page");
        let scope = state
            .tab_scopes
            .entry((profile_key.to_owned(), tab_id))
            .or_default();
        if is_top_level
            && is_page
            && scope.main_url.is_none()
            && let Some(url) = verified_bridge_url(Some(raw_url))
        {
            scope.main_url = Some(url.to_owned());
            scope.main_origin = normalize_bridge_origin(url);
        }
        if blocked {
            scope.self_origin_tainted = true;
        }
    }
}

/// The document each tab of a connection shows, by the loader id of its main frame.
pub(super) type TabDocuments = Arc<StdMutex<HashMap<i64, String>>>;

/// Takes the tab's document, origin, and Layer 3 self-origin taint state from main/child frame
/// navigations, same-document navigations, and child target attachments.
pub(super) fn follow_navigation(
    inner: &BrokerInner,
    documents: &TabDocuments,
    profile_key: &str,
    tab_id: i64,
    msg: &Value,
) {
    let method = msg["method"].as_str().unwrap_or_default();
    if method == "Target.attachedToTarget" {
        let target_url = msg["params"]["targetInfo"]["url"].as_str();
        if let Some(url) = target_url
            && let Ok(mut reg) = BRIDGE_SCOPES.lock()
        {
            let state = reg.entry_mut(&inner.epoch);
            if check_bridge_url_with_custom(&state.custom_self_origins, url).is_some() {
                state
                    .tab_scopes
                    .entry((profile_key.to_owned(), tab_id))
                    .or_default()
                    .self_origin_tainted = true;
            }
        }
        return;
    }
    if method == "Page.navigatedWithinDocument" {
        let nav_url = msg["params"]["url"].as_str();
        let frame_id = msg["params"]["frameId"].as_str();
        if let Some(url) = nav_url
            && let Ok(mut reg) = BRIDGE_SCOPES.lock()
        {
            let state = reg.entry_mut(&inner.epoch);
            let blocked = check_bridge_url_with_custom(&state.custom_self_origins, url).is_some();
            let scope = state
                .tab_scopes
                .entry((profile_key.to_owned(), tab_id))
                .or_default();
            let is_known_main = msg["sessionId"].is_null()
                && frame_id.is_some()
                && scope.main_frame_id.as_deref() == frame_id;
            if is_known_main && let Some(verified) = verified_bridge_url(Some(url)) {
                scope.main_url = Some(verified.to_owned());
                scope.main_origin = normalize_bridge_origin(verified);
            }
            if blocked {
                scope.self_origin_tainted = true;
            }
        }
        return;
    }
    let frame = &msg["params"]["frame"];
    if method != "Page.frameNavigated" {
        return;
    }
    let is_main_frame = msg["sessionId"].is_null() && frame["parentId"].is_null();
    let frame_url = frame["url"].as_str();

    if let Ok(mut reg) = BRIDGE_SCOPES.lock() {
        let state = reg.entry_mut(&inner.epoch);
        let frame_blocked = frame_url
            .is_some_and(|u| check_bridge_url_with_custom(&state.custom_self_origins, u).is_some());
        let scope = state
            .tab_scopes
            .entry((profile_key.to_owned(), tab_id))
            .or_default();
        if is_main_frame {
            scope.main_frame_id = frame["id"]
                .as_str()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned);
            let verified = verified_bridge_url(frame_url);
            scope.main_url = verified.map(str::to_owned);
            scope.main_origin = verified.and_then(normalize_bridge_origin);
            scope.self_origin_tainted = frame_blocked;
        } else if frame_blocked {
            // A child iframe navigating to GOAT's own control UI or metadata taints the tab
            // until the main frame navigates to a verified clean document.
            scope.self_origin_tainted = true;
        }
    }

    if !is_main_frame {
        return;
    }
    if let Ok(mut documents) = documents.lock() {
        match frame["loaderId"].as_str() {
            Some(loader) => documents.insert(tab_id, loader.to_owned()),
            None => documents.remove(&tab_id),
        };
    }
    if let Ok(mut map) = inner.tab_origins.lock() {
        let tab = (profile_key.to_owned(), tab_id);
        match frame_url.and_then(crate::secrets::normalize_secret_origin) {
            Some(origin) => map.insert(tab, origin),
            None => map.remove(&tab),
        };
    }
}

/// Names the page an input is meant for, so the extension can refuse it when another one has come up on the way.
pub(super) fn name_document(
    inner: &BrokerInner,
    profile_key: &str,
    tab_id: i64,
    frame: &mut Value,
) {
    let method = frame["method"].as_str().unwrap_or_default();
    if !(method.starts_with("Input.") || method == "DOM.setFileInputFiles")
        || !frame["sessionId"].is_null()
    {
        return;
    }
    let loader = inner.sessions.lock().ok().and_then(|sessions| {
        let documents = sessions.get(profile_key)?.documents.lock().ok()?;
        documents.get(&tab_id).cloned()
    });
    if let Some(loader) = loader {
        frame["loaderId"] = json!(loader);
    }
}

/// Any event from a tab tainted by a GOAT self-origin or metadata target is dropped fail-closed.
/// Content/observation events on tabs without verified scope are also dropped fail-closed.
pub(super) fn may_emit(inner: &BrokerInner, profile_key: &str, tab_id: i64, method: &str) -> bool {
    let tracked_origin = inner
        .tab_origins
        .lock()
        .ok()
        .and_then(|map| map.get(&(profile_key.to_owned(), tab_id)).cloned());
    let (scope_tainted, has_verified_scope) = match BRIDGE_SCOPES.lock() {
        Ok(reg) => {
            let empty: &[(String, Option<u16>)] = &[];
            let custom = reg
                .get(&inner.epoch)
                .map(|s| s.custom_self_origins.as_slice())
                .unwrap_or(empty);
            let scope = reg
                .get(&inner.epoch)
                .and_then(|s| s.tab_scopes.get(&(profile_key.to_owned(), tab_id)));
            let tab_blocked = scope.is_some_and(|s| {
                s.self_origin_tainted
                    || s.main_url
                        .as_deref()
                        .is_some_and(|u| check_bridge_url_with_custom(custom, u).is_some())
            });
            let origin_blocked = tracked_origin
                .as_deref()
                .is_some_and(|o| check_bridge_url_with_custom(custom, o).is_some());
            let verified = scope.is_some_and(|s| s.main_url.is_some()) || tracked_origin.is_some();
            (tab_blocked || origin_blocked, verified)
        }
        Err(_) => (true, false),
    };
    if scope_tainted || (!has_verified_scope && !is_lifecycle_event(method)) {
        return false;
    }

    if method != "Page.screencastFrame" || !inner.origin_grants.has_restrictions(profile_key) {
        return true;
    }
    tracked_origin.is_some_and(|origin| {
        inner
            .origin_grants
            .check_origin(profile_key, &origin)
            .is_ok()
    })
}

fn verify_bridge_scope(
    inner: &BrokerInner,
    profile_key: &str,
    tab_id: i64,
    method: &str,
    params: &Value,
) -> Result<(), ChromeBridgeError> {
    verify_bridge_scope_with_sent(inner, profile_key, tab_id, method, params, true)
}

fn verify_bridge_scope_with_sent(
    inner: &BrokerInner,
    profile_key: &str,
    tab_id: i64,
    method: &str,
    params: &Value,
    nothing_sent: bool,
) -> Result<(), ChromeBridgeError> {
    if tab_id <= 0 {
        return Err(bridge_scope_error(
            "invalid_params",
            format!("Invalid tab id {tab_id} rejected by host bridge-scope verification."),
            nothing_sent,
        ));
    }
    check_method(method)?;
    let custom = snapshot_custom_self_origins(&inner.epoch).map_err(|()| {
        bridge_scope_error(
            "blocked_host",
            "Host bridge-scope state unavailable; failing closed.".to_owned(),
            nothing_sent,
        )
    })?;
    if let Some((code, message)) = scan_cdp_params_for_blocked_url(&custom, params, 0, None) {
        return Err(bridge_scope_error(code, message, nothing_sent));
    }
    let tracked_origin = inner
        .tab_origins
        .lock()
        .ok()
        .and_then(|map| map.get(&(profile_key.to_owned(), tab_id)).cloned());
    if let Some(ref origin) = tracked_origin
        && let Some((code, message)) = check_bridge_url_with_custom(&custom, origin)
    {
        return Err(bridge_scope_error(code, message, nothing_sent));
    }
    let (scope_blocked, has_scope_url) = match BRIDGE_SCOPES.lock() {
        Ok(reg) => {
            let scope = reg
                .get(&inner.epoch)
                .and_then(|s| s.tab_scopes.get(&(profile_key.to_owned(), tab_id)));
            let blocked = scope.and_then(|s| {
                if s.self_origin_tainted {
                    return Some((
                        "blocked_host",
                        "Tab is blocked by host bridge-scope self-origin protection.".to_owned(),
                    ));
                }
                s.main_url
                    .as_deref()
                    .and_then(|u| check_bridge_url_with_custom(&custom, u))
            });
            (blocked, scope.is_some_and(|s| s.main_url.is_some()))
        }
        Err(_) => (
            Some((
                "blocked_host",
                "Host bridge-scope state unavailable; failing closed.".to_owned(),
            )),
            false,
        ),
    };
    if let Some((code, message)) = scope_blocked {
        return Err(bridge_scope_error(code, message, nothing_sent));
    }
    if !has_scope_url && tracked_origin.is_none() && !is_bootstrap_or_cleanup_method(method) {
        let code = if inner.origin_grants.has_restrictions(profile_key) {
            "origin_grant_revoked"
        } else {
            "blocked_host"
        };
        return Err(bridge_scope_error(
            code,
            format!(
                "Tab {tab_id} has no verified bridge scope for {method}; refusing fail-closed."
            ),
            nothing_sent,
        ));
    }
    Ok(())
}

fn poison_tab_self_origin_from_extension_refusal(
    inner: &BrokerInner,
    profile_key: &str,
    tab_id: i64,
    err: &ChromeBridgeError,
) {
    let ChromeBridgeError::Remote { code, message, .. } = err else {
        return;
    };
    if code != "blocked_host" {
        return;
    }
    let main_marker = message.starts_with(
        "Self-origin protection blocked access: GOAT control UI detected via DOM marker",
    );
    let embedded_marker = message.starts_with(
        "Self-origin protection blocked access: GOAT control UI detected in embedded frame via DOM marker",
    );
    if !main_marker && !embedded_marker {
        return;
    }
    let known_origin = inner
        .tab_origins
        .lock()
        .ok()
        .and_then(|map| map.get(&(profile_key.to_owned(), tab_id)).cloned());
    if let Ok(mut reg) = BRIDGE_SCOPES.lock() {
        let state = reg.entry_mut(&inner.epoch);
        let scope = state
            .tab_scopes
            .entry((profile_key.to_owned(), tab_id))
            .or_default();
        scope.self_origin_tainted = true;
        // Main-frame marker promotes the tab's origin; embedded-frame marker promotes only the child origin hint.
        let origin_to_register = if main_marker {
            scope.main_origin.clone().or(known_origin)
        } else {
            extract_embedded_origin_hint(message).and_then(normalize_bridge_origin)
        };
        if let Some(origin) = origin_to_register
            && let Some(parsed) = egress::parse_self_origin_entry(&origin)
            && !state.custom_self_origins.contains(&parsed)
            && state.custom_self_origins.len() < MAX_CUSTOM_SELF_ORIGINS
        {
            state.custom_self_origins.push(parsed);
        }
    }
}

impl ChromeBridgeBrokerHandle {
    /// Registers a custom or reverse-proxied GOAT control UI origin/host on this broker's
    /// Layer 3 bridge-scope guard (so calls and events targeting it fail closed immediately).
    pub fn register_self_control_origin(&self, origin_or_url: &str) -> bool {
        let Some(parsed) = egress::parse_self_origin_entry(origin_or_url) else {
            return false;
        };
        let Ok(mut reg) = BRIDGE_SCOPES.lock() else {
            return false;
        };
        let state = reg.entry_mut(&self.inner.epoch);
        if state.custom_self_origins.contains(&parsed)
            || state.custom_self_origins.len() >= MAX_CUSTOM_SELF_ORIGINS
        {
            return false;
        }
        state.custom_self_origins.push(parsed);
        true
    }

    /// True when `raw_url` matches a built-in, env-configured, or broker-registered GOAT control UI origin.
    pub fn is_self_control_url(&self, raw_url: &str) -> bool {
        if egress::is_goat_control_origin(raw_url) {
            return true;
        }
        let Ok(parsed) = Url::parse(raw_url.trim()) else {
            return false;
        };
        if parsed.scheme() == "blob" {
            return self.is_self_control_url(parsed.path());
        }
        let Some(host) = parsed.host_str() else {
            return false;
        };
        let Ok(custom) = snapshot_custom_self_origins(&self.inner.epoch) else {
            return true;
        };
        matches_custom_self_origins(&custom, host, parsed.port_or_known_default())
    }

    /// Records the full `http(s)` URL of `(profile_key, tab_id)` in Layer 3 bridge-scope state
    /// (covering user-reachable local/VPN plain-`http://` sites as well as `https://` tabs).
    pub fn record_bridge_tab_url(&self, profile_key: &str, tab_id: i64, url: &str) {
        self.record_tab_url(profile_key, tab_id, url);
        if let Ok(mut reg) = BRIDGE_SCOPES.lock() {
            let state = reg.entry_mut(&self.inner.epoch);
            let blocked = check_bridge_url_with_custom(&state.custom_self_origins, url).is_some();
            let scope = state
                .tab_scopes
                .entry((profile_key.to_owned(), tab_id))
                .or_default();
            scope.main_url = verified_bridge_url(Some(url)).map(str::to_owned);
            scope.main_origin = normalize_bridge_origin(url);
            scope.self_origin_tainted = blocked;
        }
    }

    /// Runs Layer 3 host bridge-scope verification before sending any CDP command to Chrome.
    pub fn check_bridge_scope(
        &self,
        profile_key: &str,
        tab_id: i64,
        method: &str,
        params: &Value,
    ) -> Result<(), ChromeBridgeError> {
        verify_bridge_scope(&self.inner, profile_key, tab_id, method, params)
    }

    /// Send a cdp.call frame to the specified profile/tab/(optional child sessionId) and await cdp.res. A page script
    /// the extension holds too goes by name, and its text follows only when that copy is another version.
    pub async fn send_cdp_call(
        &self,
        profile_key: &str,
        tab_id: i64,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, ChromeBridgeError> {
        verify_bridge_scope(&self.inner, profile_key, tab_id, method, &params)?;
        let has_catalog = named_script(method, &params).is_some()
            && self.inner.sessions.lock().is_ok_and(|sessions| {
                sessions.get(profile_key).is_some_and(|session| {
                    let negotiated = &session.info.negotiated_capabilities;
                    negotiated.iter().any(|cap| cap == SCRIPT_CATALOG)
                })
            });
        if has_catalog {
            let call = (tab_id, session_id, method);
            let answer = self
                .dispatch_cdp_call(profile_key, call, params.clone(), true, deadline)
                .await;
            match answer {
                Err(ChromeBridgeError::Remote {
                    code,
                    nothing_sent: true,
                    ..
                }) if code == NO_SCRIPT => {
                    tracing::debug!("the extension holds another version of a page script");
                }
                Err(err) => {
                    poison_tab_self_origin_from_extension_refusal(
                        &self.inner,
                        profile_key,
                        tab_id,
                        &err,
                    );
                    return Err(err);
                }
                Ok(value) => {
                    ingest_bootstrap_response(
                        &self.inner,
                        profile_key,
                        tab_id,
                        session_id,
                        method,
                        &value,
                    );
                    verify_bridge_scope_with_sent(
                        &self.inner,
                        profile_key,
                        tab_id,
                        method,
                        &params,
                        false,
                    )?;
                    return Ok(value);
                }
            }
            verify_bridge_scope(&self.inner, profile_key, tab_id, method, &params)?;
        }
        let result = self
            .dispatch_cdp_call(
                profile_key,
                (tab_id, session_id, method),
                params.clone(),
                false,
                deadline,
            )
            .await;
        match result {
            Ok(value) => {
                ingest_bootstrap_response(
                    &self.inner,
                    profile_key,
                    tab_id,
                    session_id,
                    method,
                    &value,
                );
                verify_bridge_scope_with_sent(
                    &self.inner,
                    profile_key,
                    tab_id,
                    method,
                    &params,
                    false,
                )?;
                Ok(value)
            }
            Err(err) => {
                poison_tab_self_origin_from_extension_refusal(
                    &self.inner,
                    profile_key,
                    tab_id,
                    &err,
                );
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome_bridge::tests::short_temp_dir;

    #[tokio::test]
    async fn layer3_bridge_scope_allows_local_vpn_and_blocks_goat_control_and_metadata() {
        let tmp = short_temp_dir();
        let broker = ChromeBridgeBroker::start(tmp.path(), "0.2.0").expect("start broker");
        let handle = broker.handle();
        let pk = "chrome:test";

        // Register a custom reverse-proxied GOAT control UI origin on this broker.
        assert!(handle.register_self_control_origin("https://goat.corp.internal"));
        assert!(handle.register_self_control_origin("http://10.0.1.50:8080/"));

        // 1. User-reachable localhost & corporate VPN / RFC1918 sites pass Layer 3 bridge-scope checks.
        for allowed_url in [
            "http://localhost:3000/dashboard",
            "http://127.0.0.1:8080/app",
            "http://[::1]:5173/",
            "http://10.0.0.5/tracker",
            "http://192.168.1.20/router",
            "https://nas.tail1234.ts.net/",
            "https://wiki.internal/docs",
            "https://docs.goat.si/",
        ] {
            handle.record_bridge_tab_url(pk, 10, allowed_url);
            assert!(
                handle
                    .check_bridge_scope(pk, 10, "Page.captureScreenshot", &json!({}))
                    .is_ok(),
                "expected Layer 3 allow on tab URL {allowed_url}"
            );
            assert!(
                handle
                    .check_bridge_scope(pk, 10, "Page.navigate", &json!({ "url": allowed_url }))
                    .is_ok(),
                "expected Layer 3 allow navigating to {allowed_url}"
            );
            assert!(
                may_emit(&handle.inner, pk, 10, "Page.screencastFrame"),
                "expected screencast allowed on {allowed_url}"
            );
        }

        // 2. Built-in GOAT control origins, local control/bridge ports, custom/proxied domains,
        //    and cloud metadata targets ALL fail closed across CDP params, tracked tab state, and events.
        for blocked_url in [
            "https://app.trygoat.ai/",
            "https://nightly.app.trygoat.ai/threads",
            "https://app.goat.si/",
            "http://127.0.0.1:3873/",
            "http://localhost:3874/",
            "http://[::1]:3875/",
            "http://localhost:5733/",
            "http://127.0.0.1:17831/chrome-bridge",
            "https://goat.corp.internal/threads",
            "http://10.0.1.50:8080/settings",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.100.100.200/latest/meta-data/",
            "http://metadata.azure.internal/",
            "http://[fe80::1]/",
            "http://[fd00:ec2::254]/",
            "blob:https://app.trygoat.ai/uuid",
        ] {
            // Parameter check on clean tab
            handle.record_bridge_tab_url(pk, 20, "http://localhost:3000/");
            let nav_err = handle
                .check_bridge_scope(pk, 20, "Page.navigate", &json!({ "url": blocked_url }))
                .expect_err(&format!("expected nav block for {blocked_url}"));
            assert_eq!(nav_err.wire_code(), "blocked_host");

            // Tracked tab check + event suppression (even without origin_grants restrictions!)
            handle.record_bridge_tab_url(pk, 21, blocked_url);
            let read_err = handle
                .check_bridge_scope(pk, 21, "Accessibility.getFullAXTree", &json!({}))
                .expect_err(&format!("expected tab block for {blocked_url}"));
            assert_eq!(read_err.wire_code(), "blocked_host");
            assert!(
                !may_emit(&handle.inner, pk, 21, "Page.screencastFrame"),
                "screencast must be suppressed for {blocked_url}"
            );
            assert!(
                !may_emit(&handle.inner, pk, 21, "Log.entryAdded"),
                "logs must be suppressed for {blocked_url}"
            );
            assert!(
                !may_emit(&handle.inner, pk, 21, "Runtime.exceptionThrown"),
                "exceptions must be suppressed for {blocked_url}"
            );
            assert!(
                !may_emit(&handle.inner, pk, 21, "Page.javascriptDialogOpening"),
                "dialogs must be suppressed for {blocked_url}"
            );
            assert!(
                !may_emit(&handle.inner, pk, 21, "Fetch.requestPaused"),
                "fetch events must be suppressed for {blocked_url}"
            );
        }

        // 3. Child iframe navigating to GOAT control UI taints the tab until main frame navigates away.
        let docs = TabDocuments::default();
        follow_navigation(
            &handle.inner,
            &docs,
            pk,
            30,
            &json!({
                "method": "Page.frameNavigated",
                "params": { "frame": { "id": "main", "loaderId": "L1", "url": "http://10.0.0.5/app" } }
            }),
        );
        assert!(
            handle
                .check_bridge_scope(pk, 30, "DOM.getDocument", &json!({}))
                .is_ok()
        );
        follow_navigation(
            &handle.inner,
            &docs,
            pk,
            30,
            &json!({
                "method": "Page.frameNavigated",
                "params": { "frame": { "id": "sub", "parentId": "main", "url": "https://goat.corp.internal/" } }
            }),
        );
        assert_eq!(
            handle
                .check_bridge_scope(pk, 30, "DOM.getDocument", &json!({}))
                .expect_err("child iframe GOAT embed must taint tab")
                .wire_code(),
            "blocked_host"
        );
        assert!(!may_emit(&handle.inner, pk, 30, "Page.screencastFrame"));

        // Navigating the main frame to a clean URL clears the taint.
        follow_navigation(
            &handle.inner,
            &docs,
            pk,
            30,
            &json!({
                "method": "Page.frameNavigated",
                "params": { "frame": { "id": "main", "loaderId": "L2", "url": "http://10.0.0.5/clean" } }
            }),
        );
        assert!(
            handle
                .check_bridge_scope(pk, 30, "DOM.getDocument", &json!({}))
                .is_ok()
        );

        // 4. Child Target.attachedToTarget with GOAT URL taints tab; transient probe errors do not poison.
        follow_navigation(
            &handle.inner,
            &docs,
            pk,
            30,
            &json!({
                "method": "Target.attachedToTarget",
                "params": { "targetInfo": { "type": "iframe", "url": "https://app.trygoat.ai/embed" } }
            }),
        );
        assert_eq!(
            handle
                .check_bridge_scope(pk, 30, "Page.captureScreenshot", &json!({}))
                .expect_err("attached GOAT child target must taint tab")
                .wire_code(),
            "blocked_host"
        );
        handle.record_bridge_tab_url(pk, 41, "https://transient-error.corp/app");
        poison_tab_self_origin_from_extension_refusal(
            &handle.inner,
            pk,
            41,
            &ChromeBridgeError::Remote {
                code: "blocked_host".to_owned(),
                cdp_code: None,
                message: "Self-origin DOM verification failed; refusing command fail-closed."
                    .to_owned(),
                nothing_sent: true,
                next_step: None,
            },
        );
        assert!(!handle.is_self_control_url("https://transient-error.corp/app"));

        // 5. Unverified tabs fail closed on content calls & events; bootstrap Page.getFrameTree seeds scope.
        assert_eq!(
            handle
                .check_bridge_scope(pk, 99, "Runtime.evaluate", &json!({}))
                .expect_err("unverified tab must reject content call")
                .wire_code(),
            "blocked_host"
        );
        assert!(
            handle
                .check_bridge_scope(pk, 99, "Page.getFrameTree", &json!({}))
                .is_ok()
        );
        assert!(!may_emit(&handle.inner, pk, 99, "Page.screencastFrame"));
        assert!(!may_emit(&handle.inner, pk, 99, "Log.entryAdded"));
        assert!(may_emit(&handle.inner, pk, 99, "Page.frameNavigated"));
        // Child session or empty-URL Page.getFrameTree MUST NOT seed parent scope; top-level does.
        ingest_bootstrap_response(
            &handle.inner,
            pk,
            99,
            Some("child-sess-1"),
            "Page.getFrameTree",
            &json!({ "frameTree": { "frame": { "id": "child99", "url": "http://10.0.0.9/child" } } }),
        );
        assert_eq!(
            handle
                .check_bridge_scope(pk, 99, "Runtime.evaluate", &json!({}))
                .expect_err("child Page.getFrameTree must not seed parent scope")
                .wire_code(),
            "blocked_host"
        );
        ingest_bootstrap_response(
            &handle.inner,
            pk,
            99,
            None,
            "Page.getFrameTree",
            &json!({ "frameTree": { "frame": { "id": "main99", "url": "" } } }),
        );
        assert_eq!(
            handle
                .check_bridge_scope(pk, 99, "Runtime.evaluate", &json!({}))
                .expect_err("empty URL must not seed verified scope")
                .wire_code(),
            "blocked_host"
        );
        ingest_bootstrap_response(
            &handle.inner,
            pk,
            99,
            None,
            "Page.getFrameTree",
            &json!({ "frameTree": { "frame": { "id": "main99", "url": "http://10.0.0.9/app" } } }),
        );
        assert!(
            handle
                .check_bridge_scope(pk, 99, "Runtime.evaluate", &json!({}))
                .is_ok()
        );
        // Blocked child session Page.getFrameTree still taints the tab without overwriting parent URL.
        ingest_bootstrap_response(
            &handle.inner,
            pk,
            99,
            Some("child-sess-2"),
            "Page.getFrameTree",
            &json!({ "frameTree": { "frame": { "id": "evil", "url": "https://app.trygoat.ai/embed" } } }),
        );
        assert_eq!(
            handle
                .check_bridge_scope(pk, 99, "Runtime.evaluate", &json!({}))
                .expect_err("blocked child Page.getFrameTree must taint tab")
                .wire_code(),
            "blocked_host"
        );
        // Same-document subframe event does not overwrite parent URL on a clean tab.
        handle.record_bridge_tab_url(pk, 98, "http://10.0.0.9/app");
        follow_navigation(
            &handle.inner,
            &docs,
            pk,
            98,
            &json!({ "method": "Page.navigatedWithinDocument", "params": { "frameId": "sub98", "url": "http://10.0.0.9/sub" } }),
        );
        assert!(may_emit(&handle.inner, pk, 98, "Page.screencastFrame"));

        // 6. Post-dispatch rejection sets nothing_sent = false; embedded-frame marker promotes child origin only (incl. IPv6).
        handle.record_bridge_tab_url(pk, 42, "https://clean-parent.corp/page");
        for (tab_id, origin_tag, expected_blocked) in [
            (
                42,
                "<origin=https://embedded-goat.corp>",
                "https://embedded-goat.corp/other",
            ),
            (43, "<origin=http://[::1]:8080>", "http://[::1]:8080/ui"),
        ] {
            handle.record_bridge_tab_url(pk, tab_id, "https://clean-parent.corp/page");
            poison_tab_self_origin_from_extension_refusal(
                &handle.inner,
                pk,
                tab_id,
                &ChromeBridgeError::Remote {
                    code: "blocked_host".to_owned(),
                    cdp_code: None,
                    message: format!(
                        "Self-origin protection blocked access: GOAT control UI detected in embedded frame via DOM marker ([data-goat2-composer]) {origin_tag}."
                    ),
                    nothing_sent: true,
                    next_step: None,
                },
            );
            assert!(handle.is_self_control_url(expected_blocked));
        }
        assert!(!handle.is_self_control_url("https://clean-parent.corp/other"));
        let post_err = verify_bridge_scope_with_sent(
            &handle.inner,
            pk,
            42,
            "Page.captureScreenshot",
            &json!({}),
            false,
        )
        .expect_err("tainted tab must reject post-dispatch");
        assert!(matches!(
            post_err,
            ChromeBridgeError::Remote {
                nothing_sent: false,
                ..
            }
        ));

        // 7. Main-frame Layer-2 DOM marker refusal automatically poisons the custom origin in Layer 3.
        handle.record_bridge_tab_url(pk, 40, "https://discovered-proxy.corp/ui");
        assert!(!handle.is_self_control_url("https://discovered-proxy.corp/other"));
        poison_tab_self_origin_from_extension_refusal(
            &handle.inner,
            pk,
            40,
            &ChromeBridgeError::Remote {
                code: "blocked_host".to_owned(),
                cdp_code: None,
                message: "Self-origin protection blocked access: GOAT control UI detected via DOM marker.".to_owned(),
                nothing_sent: true,
                next_step: None,
            },
        );
        assert!(handle.is_self_control_url("https://discovered-proxy.corp/other"));
        assert_eq!(
            handle
                .check_bridge_scope(pk, 40, "Page.captureScreenshot", &json!({}))
                .expect_err("poisoned")
                .wire_code(),
            "blocked_host"
        );
        broker.shutdown().await;
    }
}
