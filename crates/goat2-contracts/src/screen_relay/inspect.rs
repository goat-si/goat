//! Option structs for the browser test ops: emulate, network, ws_frames and analyze (2026-12-09).
//!
//! Each struct checks its bounds on deserialization (a value outside them is refused as a whole), so
//! the host never relays an out-of-range request and the desktop re-checks only as defense in depth.

use super::ScreenRelayShortText;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

const FAIL: &str = "invalid screen relay value";

/// Smallest and largest emulated viewport edge in CSS pixels.
pub const SCREEN_TAB_VIEWPORT_MIN: u32 = 100;
pub const SCREEN_TAB_VIEWPORT_MAX: u32 = 4096;
/// Largest emulated network latency.
pub const SCREEN_TAB_LATENCY_MAX_MS: u32 = 10_000;
/// Most entries a network or ws_frames read returns (also the desktop ring size per tab).
pub const SCREEN_TAB_INSPECT_LIMIT_MAX: u16 = 200;

/// A finite device scale factor in 0.5..=4 (so equality is total).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, TS, JsonSchema)]
#[serde(transparent)]
#[ts(type = "number")]
pub struct ScreenTabScaleFactor(#[schemars(range(min = 0.5, max = 4.0))] f64);

impl Eq for ScreenTabScaleFactor {}

impl ScreenTabScaleFactor {
    pub fn new(value: f64) -> Option<Self> {
        (value.is_finite() && (0.5..=4.0).contains(&value)).then_some(Self(value))
    }
    pub fn get(self) -> f64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for ScreenTabScaleFactor {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = f64::deserialize(d).map_err(|_| serde::de::Error::custom(FAIL))?;
        Self::new(value).ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

/// An emulated viewport (CDP Emulation.setDeviceMetricsOverride).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabViewport {
    #[schemars(range(min = 100, max = 4096))]
    pub width: u32,
    #[schemars(range(min = 100, max = 4096))]
    pub height: u32,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenTabScaleFactor")]
    pub device_scale_factor: Option<ScreenTabScaleFactor>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub is_mobile: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub has_touch: Option<bool>,
}

/// Emulated prefers-color-scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ScreenTabColorScheme {
    Light,
    Dark,
    NoPreference,
}

/// Emulated prefers-reduced-motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ScreenTabReducedMotion {
    Reduce,
    NoPreference,
}

/// What an emulate request changes. Fields left out keep their current emulation; reset: true
/// (alone) clears every override. At least one field is required.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScreenTabEmulationFields {
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    viewport: Option<ScreenTabViewport>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    color_scheme: Option<ScreenTabColorScheme>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    reduced_motion: Option<ScreenTabReducedMotion>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    offline: Option<bool>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    java_script_enabled: Option<bool>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    latency_ms: Option<u32>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    reset: Option<bool>,
}

/// A checked emulate request (see [ScreenTabEmulation::new]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabEmulation {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenTabViewport")]
    pub viewport: Option<ScreenTabViewport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenTabColorScheme")]
    pub color_scheme: Option<ScreenTabColorScheme>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenTabReducedMotion")]
    pub reduced_motion: Option<ScreenTabReducedMotion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub offline: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub java_script_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "u32", range(max = 10000))]
    pub latency_ms: Option<u32>,
    /// Only true, and only alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub reset: Option<bool>,
}

impl ScreenTabEmulation {
    /// The request when every bound holds: viewport edges in 100..=4096, latency <= 10 s, at least
    /// one field, and reset only as `true` with no other field.
    pub fn new(value: Self) -> Option<Self> {
        let viewport_ok = value.viewport.as_ref().is_none_or(|v| {
            (SCREEN_TAB_VIEWPORT_MIN..=SCREEN_TAB_VIEWPORT_MAX).contains(&v.width)
                && (SCREEN_TAB_VIEWPORT_MIN..=SCREEN_TAB_VIEWPORT_MAX).contains(&v.height)
        });
        let latency_ok = value
            .latency_ms
            .is_none_or(|ms| ms <= SCREEN_TAB_LATENCY_MAX_MS);
        let others = value.viewport.is_some()
            || value.color_scheme.is_some()
            || value.reduced_motion.is_some()
            || value.offline.is_some()
            || value.java_script_enabled.is_some()
            || value.latency_ms.is_some();
        let reset_ok = match value.reset {
            None => others,
            Some(true) => !others,
            Some(false) => false,
        };
        (viewport_ok && latency_ok && reset_ok).then_some(value)
    }

    /// Whether this request clears every override.
    pub fn is_reset(&self) -> bool {
        self.reset == Some(true)
    }
}

impl<'de> Deserialize<'de> for ScreenTabEmulation {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let f = ScreenTabEmulationFields::deserialize(d)?;
        Self::new(Self {
            viewport: f.viewport,
            color_scheme: f.color_scheme,
            reduced_motion: f.reduced_motion,
            offline: f.offline,
            java_script_enabled: f.java_script_enabled,
            latency_ms: f.latency_ms,
            reset: f.reset,
        })
        .ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

/// Resource types a network read can filter on (CDP Network.ResourceType, lowercased).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabResourceType {
    Document,
    Stylesheet,
    Image,
    Media,
    Font,
    Script,
    Xhr,
    Fetch,
    EventSource,
    Websocket,
    Manifest,
    Ping,
    Preflight,
    Other,
}

/// WebSocket frame direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabWsDirection {
    Sent,
    Received,
}

fn limit_ok(limit: Option<u16>) -> bool {
    limit.is_none_or(|n| (1..=SCREEN_TAB_INSPECT_LIMIT_MAX).contains(&n))
}

fn method_ok(method: Option<&ScreenRelayShortText>) -> bool {
    method.is_none_or(|m| {
        let m = m.as_str();
        (1..=16).contains(&m.len()) && m.bytes().all(|b| b.is_ascii_alphabetic())
    })
}

/// Filters for a network read. Every field is optional; entries match all given filters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabNetworkQuery {
    /// Substring of the (redacted) request url.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayShortText")]
    pub url: Option<ScreenRelayShortText>,
    /// HTTP method, letters only (matched case-insensitively).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayShortText")]
    pub method: Option<ScreenRelayShortText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "u16", range(min = 100, max = 599))]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenTabResourceType")]
    pub resource_type: Option<ScreenTabResourceType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub failed_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "u16", range(min = 1, max = 200))]
    pub limit: Option<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NetworkQueryFields {
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    url: Option<ScreenRelayShortText>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    method: Option<ScreenRelayShortText>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    status: Option<u16>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    resource_type: Option<ScreenTabResourceType>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    failed_only: Option<bool>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    limit: Option<u16>,
}

impl ScreenTabNetworkQuery {
    /// The query when its bounds hold: status 100..=599, limit 1..=200, method letters only.
    pub fn new(value: Self) -> Option<Self> {
        let status_ok = value.status.is_none_or(|s| (100..=599).contains(&s));
        (status_ok && limit_ok(value.limit) && method_ok(value.method.as_ref())).then_some(value)
    }
}

impl<'de> Deserialize<'de> for ScreenTabNetworkQuery {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let f = NetworkQueryFields::deserialize(d)?;
        Self::new(Self {
            url: f.url,
            method: f.method,
            status: f.status,
            resource_type: f.resource_type,
            failed_only: f.failed_only,
            limit: f.limit,
        })
        .ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

/// Filters for a WebSocket frame read.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabWsQuery {
    /// Substring of the (redacted) socket url.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayShortText")]
    pub url: Option<ScreenRelayShortText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenTabWsDirection")]
    pub direction: Option<ScreenTabWsDirection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "u16", range(min = 1, max = 200))]
    pub limit: Option<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WsQueryFields {
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    url: Option<ScreenRelayShortText>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    direction: Option<ScreenTabWsDirection>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    limit: Option<u16>,
}

impl ScreenTabWsQuery {
    pub fn new(value: Self) -> Option<Self> {
        limit_ok(value.limit).then_some(value)
    }
}

impl<'de> Deserialize<'de> for ScreenTabWsQuery {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let f = WsQueryFields::deserialize(d)?;
        Self::new(Self {
            url: f.url,
            direction: f.direction,
            limit: f.limit,
        })
        .ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

#[cfg(test)]
mod tests {
    use super::super::ScreenTabRequest;
    use serde_json::json;

    fn tab() -> serde_json::Value {
        json!({"threadId":"t","tabId":"a","generation":1})
    }

    fn parses(value: serde_json::Value) -> bool {
        serde_json::from_value::<ScreenTabRequest>(value.clone())
            .map(|r| !matches!(r, ScreenTabRequest::Unknown(_)))
            .unwrap_or(false)
    }

    #[test]
    fn emulate_accepts_bounded_options_and_roundtrips() {
        for emulation in [
            json!({"viewport":{"width":390,"height":844,"deviceScaleFactor":3.0,"isMobile":true,"hasTouch":true}}),
            json!({"colorScheme":"dark","reducedMotion":"reduce"}),
            json!({"colorScheme":"no-preference"}),
            json!({"offline":true,"latencyMs":400}),
            json!({"reset":true}),
        ] {
            let op = json!({"op":"emulate","tabRef":tab(),"emulation":emulation});
            let parsed: ScreenTabRequest = serde_json::from_value(op.clone()).unwrap();
            assert_eq!(serde_json::to_value(&parsed).unwrap(), op);
        }
    }

    #[test]
    fn emulate_refuses_out_of_bounds_mixed_reset_and_empty() {
        for emulation in [
            json!({}),
            json!({"reset":false}),
            json!({"reset":true,"colorScheme":"dark"}),
            json!({"viewport":{"width":99,"height":800}}),
            json!({"viewport":{"width":1280,"height":4097}}),
            json!({"viewport":{"width":1280,"height":800,"deviceScaleFactor":0.25}}),
            json!({"viewport":{"width":1280,"height":800,"zoom":2}}),
            json!({"latencyMs":10001}),
            json!({"colorScheme":"sepia"}),
            json!({"offline":null}),
            json!({"geolocation":{"latitude":1}}),
        ] {
            let op = json!({"op":"emulate","tabRef":tab(),"emulation":emulation});
            assert!(!parses(op.clone()), "{op}");
        }
    }

    #[test]
    fn network_and_ws_queries_check_their_bounds() {
        for ok in [
            json!({"op":"network","tabRef":tab(),"query":{}}),
            json!({"op":"network","tabRef":tab(),"query":{"url":"/api/","method":"POST","status":500,"resourceType":"fetch","failedOnly":true,"limit":200}}),
            json!({"op":"ws_frames","tabRef":tab(),"query":{"url":"wss://","direction":"received","limit":1}}),
            json!({"op":"analyze","tabRef":tab()}),
        ] {
            let parsed: ScreenTabRequest = serde_json::from_value(ok.clone()).unwrap();
            assert_eq!(serde_json::to_value(&parsed).unwrap(), ok);
        }
        for bad in [
            json!({"op":"network","tabRef":tab(),"query":{"limit":0}}),
            json!({"op":"network","tabRef":tab(),"query":{"limit":201}}),
            json!({"op":"network","tabRef":tab(),"query":{"status":99}}),
            json!({"op":"network","tabRef":tab(),"query":{"method":"GET /x"}}),
            json!({"op":"network","tabRef":tab(),"query":{"resourceType":"beacon"}}),
            json!({"op":"network","tabRef":tab(),"query":{"headers":true}}),
            json!({"op":"network","tabRef":tab(),"query":{"includeBody":true}}),
            json!({"op":"ws_frames","tabRef":tab(),"query":{"direction":"both"}}),
            json!({"op":"ws_frames","tabRef":tab(),"query":{"limit":500}}),
            json!({"op":"analyze","tabRef":tab(),"deep":true}),
        ] {
            assert!(!parses(bad.clone()), "{bad}");
        }
    }
}
