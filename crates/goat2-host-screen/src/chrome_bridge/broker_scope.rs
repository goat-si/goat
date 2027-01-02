//! Layer 3 host bridge-scope URL, frame-tree, and custom self-origin state helpers
//! split from `broker_allowlist.rs` to keep each module focused and under 1000 lines.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{LazyLock, Mutex as StdMutex};

use serde_json::Value;
use url::Url;

use crate::direct_cdp::egress;

pub(super) const MAX_TRACKED_EPOCHS: usize = 64;
pub(super) const MAX_CUSTOM_SELF_ORIGINS: usize = 256;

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
pub(super) struct TabScope {
    pub(super) main_frame_id: Option<String>,
    pub(super) main_url: Option<String>,
    pub(super) main_origin: Option<String>,
    pub(super) self_origin_tainted: bool,
}

#[derive(Default)]
pub(super) struct BrokerScopeState {
    pub(super) tab_scopes: HashMap<(String, i64), TabScope>,
    pub(super) custom_self_origins: Vec<(String, Option<u16>)>,
}

#[derive(Default)]
pub(super) struct ScopeRegistry {
    order: VecDeque<String>,
    by_epoch: HashMap<String, BrokerScopeState>,
}

impl ScopeRegistry {
    pub(super) fn entry_mut(&mut self, epoch: &str) -> &mut BrokerScopeState {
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

    pub(super) fn get(&self, epoch: &str) -> Option<&BrokerScopeState> {
        self.by_epoch.get(epoch)
    }
}

pub(super) static BRIDGE_SCOPES: LazyLock<StdMutex<ScopeRegistry>> =
    LazyLock::new(|| StdMutex::new(ScopeRegistry::default()));

pub(super) fn is_bootstrap_or_cleanup_method(method: &str) -> bool {
    matches!(
        method,
        "Page.enable"
            | "Page.disable"
            | "Page.getFrameTree"
            | "Page.navigate"
            | "Page.reload"
            | "Page.stopLoading"
            | "Page.stopScreencast"
            | "Page.bringToFront"
            | "DOM.enable"
            | "DOM.disable"
            | "Runtime.enable"
            | "Runtime.disable"
            | "Network.enable"
            | "Network.disable"
            | "Accessibility.enable"
            | "Accessibility.disable"
            | "Log.enable"
            | "Log.disable"
            | "Fetch.disable"
            | "Emulation.setDeviceMetricsOverride"
            | "Emulation.clearDeviceMetricsOverride"
            | "Target.setAutoAttach"
            | "Target.getTargetInfo"
    )
}

pub(super) fn is_lifecycle_event(method: &str) -> bool {
    matches!(
        method,
        "Page.frameNavigated"
            | "Page.navigatedWithinDocument"
            | "Page.loadEventFired"
            | "Page.domContentEventFired"
            | "Page.frameStartedLoading"
            | "Page.frameStoppedLoading"
            | "Page.frameAttached"
            | "Page.frameDetached"
            | "Target.attachedToTarget"
            | "Target.detachedFromTarget"
            | "Target.targetDestroyed"
            | "Target.targetCrashed"
    )
}

/// Returns `Some(trimmed)` only for a non-empty parseable URL eligible to establish tab scope.
pub(super) fn verified_bridge_url(raw: Option<&str>) -> Option<&str> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("about:blank") || normalize_bridge_origin(trimmed).is_some() {
        return Some(trimmed);
    }
    let parsed = Url::parse(trimmed).ok()?;
    matches!(parsed.scheme(), "file").then_some(trimmed)
}

/// Extracts an IPv6-safe canonical origin tag (`<origin=...>`) from a Layer 2 embedded refusal message.
pub(super) fn extract_embedded_origin_hint(message: &str) -> Option<&str> {
    let (_, after) = message.split_once("<origin=")?;
    let (origin, _) = after.split_once('>')?;
    let trimmed = origin.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Normalizes any `http(s)` or `ws(s)` URL (including user-reachable localhost/RFC1918/VPN sites)
/// to its canonical `scheme://host[:port]` origin string.
pub(super) fn normalize_bridge_origin(raw: &str) -> Option<String> {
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

pub(super) fn matches_custom_self_origins(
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

pub(super) fn check_bridge_url_with_custom(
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

pub(super) fn snapshot_custom_self_origins(epoch: &str) -> Result<Vec<(String, Option<u16>)>, ()> {
    let guard = BRIDGE_SCOPES.lock().map_err(|_| ())?;
    Ok(guard
        .get(epoch)
        .map(|s| s.custom_self_origins.clone())
        .unwrap_or_default())
}

pub(super) fn scan_cdp_params_for_blocked_url(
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

pub(super) fn frame_tree_has_blocked_url(
    custom: &[(String, Option<u16>)],
    node: &Value,
    depth: usize,
) -> bool {
    if depth > 16 {
        return true;
    }
    let frame = &node["frame"];
    if frame["url"]
        .as_str()
        .is_some_and(|u| check_bridge_url_with_custom(custom, u).is_some())
        || frame["securityOrigin"]
            .as_str()
            .is_some_and(|o| check_bridge_url_with_custom(custom, o).is_some())
    {
        return true;
    }
    node["childFrames"].as_array().is_some_and(|kids| {
        kids.iter()
            .any(|c| frame_tree_has_blocked_url(custom, c, depth + 1))
    })
}
