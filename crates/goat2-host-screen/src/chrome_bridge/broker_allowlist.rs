//! What the broker lets through to an attached Chrome tab: methods by name, page scripts by reference,
//! Layer 3 host bridge-scope & self-origin verification, and events of origins the person still grants.
//! The extension checks the same names again, plus Layer 1 origin policy and Layer 2 DOM markers
//! (`apps/chrome-extension/src/{urlGuard.ts,cdpAllowlist.ts,debuggerCommandExec.ts}`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::LazyLock;

use sha2::{Digest as _, Sha256};
use url::Url;

use super::*;
use crate::direct_cdp::{egress, scripts};

/// Negotiated when the extension holds its own copies of the page scripts.
const SCRIPT_CATALOG: &str = "script_catalog";
/// The extension has no copy with that id and hash. Nothing was sent.
const NO_SCRIPT: &str = "NO_SCRIPT";

const MAX_TRACKED_EPOCHS: usize = 64;
const MAX_CUSTOM_SELF_ORIGINS: usize = 256;

const RESTRICTED_BRIDGE_SCHEMES: &[&str] = &[
    "chrome",
    "chrome-extension",
    "chrome-search",
    "chrome-untrusted",
    "chrome-error",
    "chrome-devtools",
    "chrome-native",
    "chrome-distiller",
    "devtools",
    "edge",
    "brave",
    "opera",
    "vivaldi",
    "moz-extension",
    "safari-extension",
    "safari-web-extension",
    "ms-browser-extension",
    "javascript",
    "data",
    "view-source",
    "filesystem",
    "goat2",
    "goat2-dev",
    "goat2-nightly",
];

const URL_BEARING_PARAM_KEYS: &[&str] = &[
    "url",
    "urls",
    "origin",
    "securityOrigin",
    "ownerOrigin",
    "storageKey",
    "topLevelSite",
    "domain",
    "frameUrl",
];

#[derive(Default)]
struct TabScope {
    main_url: Option<String>,
    main_origin: Option<String>,
    self_origin_tainted: bool,
}

#[derive(Default)]
struct BrokerScopeState {
    tab_scopes: HashMap<(String, i64), TabScope>,
    custom_self_origins: Vec<(String, Option<u16>)>,
}

#[derive(Default)]
struct ScopeRegistry {
    order: VecDeque<String>,
    by_epoch: HashMap<String, BrokerScopeState>,
}

impl ScopeRegistry {
    fn entry_mut(&mut self, epoch: &str) -> &mut BrokerScopeState {
        if !self.by_epoch.contains_key(epoch) {
            if self.order.len() >= MAX_TRACKED_EPOCHS
                && let Some(oldest) = self.order.pop_front()
            {
                self.by_epoch.remove(&oldest);
            }
            self.order.push_back(epoch.to_owned());
            self.by_epoch
                .insert(epoch.to_owned(), BrokerScopeState::default());
        }
        self.by_epoch
            .get_mut(epoch)
            .expect("epoch entry inserted above")
    }

    fn get(&self, epoch: &str) -> Option<&BrokerScopeState> {
        self.by_epoch.get(epoch)
    }
}

static BRIDGE_SCOPES: LazyLock<StdMutex<ScopeRegistry>> =
    LazyLock::new(|| StdMutex::new(ScopeRegistry::default()));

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

/// Normalizes any `http(s)` or `ws(s)` URL (including user-reachable localhost/RFC1918/VPN sites)
/// to its canonical `scheme://host[:port]` origin string.
fn normalize_bridge_origin(raw: &str) -> Option<String> {
    let mut current = raw.trim().to_owned();
    for _ in 0..3 {
        let parsed = Url::parse(&current).ok()?;
        if parsed.scheme() == "blob" {
            current = parsed.path().to_owned();
            continue;
        }
        if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
            return None;
        }
        let host = parsed.host_str()?;
        let scheme = parsed.scheme();
        return match parsed.port() {
            Some(port) => Some(format!("{scheme}://{host}:{port}")),
            None => Some(format!("{scheme}://{host}")),
        };
    }
    None
}

fn matches_custom_self_origins(
    custom_self_origins: &[(String, Option<u16>)],
    host: &str,
    port: Option<u16>,
) -> bool {
    let h = egress::normalize(host);
    if h.is_empty() {
        return false;
    }
    custom_self_origins
        .iter()
        .any(|(eh, ep)| egress::matches_self_origin_entry(&h, port, eh, *ep))
}

fn check_bridge_url_with_custom(
    custom_self_origins: &[(String, Option<u16>)],
    raw: &str,
) -> Option<(&'static str, String)> {
    let mut current = raw.trim().to_owned();
    if current.is_empty() {
        return None;
    }
    // CDP storageKeys can append "^0..." suffixes after the origin.
    if let Some((before_caret, _)) = current.split_once('^')
        && before_caret.contains("://")
    {
        current = before_caret.to_owned();
    }
    for _ in 0..3 {
        let Ok(parsed) = Url::parse(&current) else {
            // Bare domain parameter (e.g. `Network.setCookie` `domain`)
            if let Some((host, port)) = egress::parse_self_origin_entry(&current) {
                if egress::is_goat_control_host_port(&host, port)
                    || matches_custom_self_origins(custom_self_origins, &host, port)
                {
                    return Some((
                        "blocked_host",
                        "GOAT control UI origin is blocked by host bridge-scope policy.".to_owned(),
                    ));
                }
                if egress::is_metadata_hostname(&host)
                    || host
                        .parse::<IpAddr>()
                        .ok()
                        .is_some_and(egress::is_metadata_or_link_local_ip)
                {
                    return Some((
                        "blocked_host",
                        "Cloud metadata / link-local target is blocked by host bridge-scope policy."
                            .to_owned(),
                    ));
                }
            }
            return None;
        };
        let scheme = parsed.scheme();
        if scheme == "blob" {
            current = parsed.path().to_owned();
            continue;
        }
        if RESTRICTED_BRIDGE_SCHEMES.contains(&scheme) {
            return Some((
                "restricted_url",
                format!("Scheme \"{scheme}:\" is blocked by host bridge-scope policy."),
            ));
        }
        if !matches!(scheme, "http" | "https" | "ws" | "wss") {
            return None;
        }
        let Some(raw_host) = parsed.host_str() else {
            return Some((
                "blocked_host",
                "Missing host is blocked by host bridge-scope policy.".to_owned(),
            ));
        };
        let port = parsed.port_or_known_default();
        if egress::is_goat_control_host_port(raw_host, port)
            || matches_custom_self_origins(custom_self_origins, raw_host, port)
        {
            return Some((
                "blocked_host",
                "GOAT control UI origin is blocked by host bridge-scope policy.".to_owned(),
            ));
        }
        let normalized_host = egress::normalize(raw_host);
        if egress::is_metadata_hostname(&normalized_host)
            || normalized_host
                .parse::<IpAddr>()
                .ok()
                .is_some_and(egress::is_metadata_or_link_local_ip)
        {
            return Some((
                "blocked_host",
                "Cloud metadata / link-local target is blocked by host bridge-scope policy."
                    .to_owned(),
            ));
        }
        return None;
    }
    Some((
        "blocked_host",
        "Nested blob URL exceeded host bridge-scope verification depth.".to_owned(),
    ))
}

fn snapshot_custom_self_origins(epoch: &str) -> Result<Vec<(String, Option<u16>)>, ()> {
    let guard = BRIDGE_SCOPES.lock().map_err(|_| ())?;
    Ok(guard
        .get(epoch)
        .map(|s| s.custom_self_origins.clone())
        .unwrap_or_default())
}

fn scan_cdp_params_for_blocked_url(
    custom_self_origins: &[(String, Option<u16>)],
    value: &Value,
    depth: usize,
    key_hint: Option<&str>,
) -> Option<(&'static str, String)> {
    if depth > 6 {
        return None;
    }
    match value {
        Value::String(s) => {
            if key_hint.is_some_and(|k| URL_BEARING_PARAM_KEYS.contains(&k)) {
                return check_bridge_url_with_custom(custom_self_origins, s);
            }
            None
        }
        Value::Array(items) => items.iter().find_map(|item| {
            scan_cdp_params_for_blocked_url(custom_self_origins, item, depth + 1, key_hint)
        }),
        Value::Object(map) => map.iter().find_map(|(k, v)| {
            scan_cdp_params_for_blocked_url(custom_self_origins, v, depth + 1, Some(k.as_str()))
        }),
        _ => None,
    }
}

fn bridge_scope_error(code: &str, message: String) -> ChromeBridgeError {
    ChromeBridgeError::Remote {
        code: code.to_owned(),
        cdp_code: None,
        message,
        nothing_sent: true,
        next_step: None,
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
        if let Some(url) = nav_url
            && let Ok(mut reg) = BRIDGE_SCOPES.lock()
        {
            let state = reg.entry_mut(&inner.epoch);
            let blocked = check_bridge_url_with_custom(&state.custom_self_origins, url).is_some();
            let scope = state
                .tab_scopes
                .entry((profile_key.to_owned(), tab_id))
                .or_default();
            if msg["sessionId"].is_null() {
                scope.main_url = Some(url.to_owned());
                scope.main_origin = normalize_bridge_origin(url);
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
            scope.main_url = frame_url.map(str::to_owned);
            scope.main_origin = frame_url.and_then(normalize_bridge_origin);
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
/// For clean tabs, `Page.screencastFrame` still honors scoped `origin_grants`.
pub(super) fn may_emit(inner: &BrokerInner, profile_key: &str, tab_id: i64, method: &str) -> bool {
    let tracked_origin = inner
        .tab_origins
        .lock()
        .ok()
        .and_then(|map| map.get(&(profile_key.to_owned(), tab_id)).cloned());
    let scope_tainted = match BRIDGE_SCOPES.lock() {
        Ok(reg) => {
            let empty: &[(String, Option<u16>)] = &[];
            let custom = reg
                .get(&inner.epoch)
                .map(|s| s.custom_self_origins.as_slice())
                .unwrap_or(empty);
            let tab_blocked = reg
                .get(&inner.epoch)
                .and_then(|s| s.tab_scopes.get(&(profile_key.to_owned(), tab_id)))
                .is_some_and(|scope| {
                    scope.self_origin_tainted
                        || scope
                            .main_url
                            .as_deref()
                            .is_some_and(|u| check_bridge_url_with_custom(custom, u).is_some())
                });
            let origin_blocked = tracked_origin
                .as_deref()
                .is_some_and(|o| check_bridge_url_with_custom(custom, o).is_some());
            tab_blocked || origin_blocked
        }
        Err(_) => true,
    };
    if scope_tainted {
        return false;
    }

    if method != "Page.screencastFrame" || !inner.origin_grants.has_restrictions(profile_key) {
        return true;
    }
    let tab = (profile_key.to_owned(), tab_id);
    let origin = inner
        .tab_origins
        .lock()
        .ok()
        .and_then(|map| map.get(&tab).cloned());
    origin.is_some_and(|origin| {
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
    if tab_id <= 0 {
        return Err(bridge_scope_error(
            "invalid_params",
            format!("Invalid tab id {tab_id} rejected by host bridge-scope verification."),
        ));
    }
    check_method(method)?;
    let custom = snapshot_custom_self_origins(&inner.epoch).map_err(|()| {
        bridge_scope_error(
            "blocked_host",
            "Host bridge-scope state unavailable; failing closed.".to_owned(),
        )
    })?;
    if let Some((code, message)) = scan_cdp_params_for_blocked_url(&custom, params, 0, None) {
        return Err(bridge_scope_error(code, message));
    }
    // Check live tracked origin in `inner.tab_origins` (populated by record_tab_url / tab.updated).
    if let Ok(map) = inner.tab_origins.lock()
        && let Some(origin) = map.get(&(profile_key.to_owned(), tab_id))
        && let Some((code, message)) = check_bridge_url_with_custom(&custom, origin)
    {
        return Err(bridge_scope_error(code, message));
    }
    // Check full Layer 3 bridge scope (covers plain http:// local/VPN tabs, child-frame taints,
    // and dynamically registered/discovered custom GOAT control UI origins).
    let scope_blocked: Option<(&'static str, String)> = match BRIDGE_SCOPES.lock() {
        Ok(reg) => reg
            .get(&inner.epoch)
            .and_then(|s| s.tab_scopes.get(&(profile_key.to_owned(), tab_id)))
            .and_then(|scope| {
                if scope.self_origin_tainted {
                    return Some((
                        "blocked_host",
                        "Tab is blocked by host bridge-scope self-origin protection.".to_owned(),
                    ));
                }
                scope
                    .main_url
                    .as_deref()
                    .and_then(|u| check_bridge_url_with_custom(&custom, u))
            }),
        Err(_) => Some((
            "blocked_host",
            "Host bridge-scope state unavailable; failing closed.".to_owned(),
        )),
    };
    if let Some((code, message)) = scope_blocked {
        return Err(bridge_scope_error(code, message));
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
    // Only poison custom origins when Layer 2 positively confirmed a GOAT control UI DOM marker,
    // never on transient probe failures or unrelated host policy messages.
    if code != "blocked_host"
        || !message.starts_with(
            "Self-origin protection blocked access: GOAT control UI detected via DOM marker",
        )
    {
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
        let candidate = scope.main_origin.clone().or(known_origin);
        if let Some(origin) = candidate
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
            scope.main_url = Some(url.to_owned());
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
                    verify_bridge_scope(&self.inner, profile_key, tab_id, method, &params)?;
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
                verify_bridge_scope(&self.inner, profile_key, tab_id, method, &params)?;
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

        // 5. Extension Layer-2 DOM marker refusal automatically poisons the custom origin in Layer 3.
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
                .expect_err("poisoned tab must fail closed")
                .wire_code(),
            "blocked_host"
        );
        broker.shutdown().await;
    }
}
