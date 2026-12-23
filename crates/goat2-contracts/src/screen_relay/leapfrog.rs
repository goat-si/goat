//! Option structs for the Browser 4.1 ops (2026-12-09): open_with_profile, wait_for_function,
//! wait_for_download, pdf, export_har, route and unroute.
//!
//! Every bounded value is a checked newtype or a struct whose Deserialize checks its bounds, so a
//! value outside them is refused as a whole: the host never relays an out-of-range request and the
//! desktop re-checks only as defense in depth.

use super::{ScreenRelayShortText, ScreenRelayText};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

const FAIL: &str = "invalid screen relay value";

/// Longest wait of a wait_for_function call.
pub const SCREEN_TAB_FUNCTION_WAIT_MAX_MS: u32 = 30_000;
/// Longest wait of a wait_for_download call (a download can outlast a page wait).
pub const SCREEN_TAB_DOWNLOAD_WAIT_MAX_MS: u32 = 120_000;
/// Longest route pattern.
pub const SCREEN_TAB_ROUTE_PATTERN_MAX_CHARS: usize = 512;
/// Most headers a route sets, removes or answers with.
pub const SCREEN_TAB_ROUTE_HEADERS_MAX: usize = 16;
/// Longest header value a route sets.
pub const SCREEN_TAB_ROUTE_HEADER_VALUE_MAX_CHARS: usize = 1_024;
/// Longest delay a route holds a request.
pub const SCREEN_TAB_ROUTE_DELAY_MAX_MS: u32 = 10_000;
/// Headers a route may never set, remove, or put in a fulfilled response: credentials,
/// cookies, Origin/Referer and the transport headers the browser owns.
pub const SCREEN_TAB_ROUTE_FORBIDDEN_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "cookie2",
    "set-cookie",
    "set-cookie2",
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "upgrade",
    "te",
    "trailer",
    "origin",
    "referer",
];

/// Default bounds of a dom_settle step.
pub const SCREEN_TAB_DOM_QUIET_DEFAULT_MS: u32 = 80;
pub const SCREEN_TAB_DOM_CEILING_DEFAULT_MS: u32 = 600;
pub const SCREEN_TAB_DOM_SETTLE_DEFAULT_MS: u32 = 1_500;

macro_rules! bounded_number {
    ($(#[$meta:meta])* $name:ident, $ty:ty, $min:expr, $max:expr) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS, JsonSchema)]
        #[serde(transparent)]
        #[ts(type = "number")]
        pub struct $name(#[schemars(range(min = $min, max = $max))] $ty);

        impl $name {
            pub fn new(value: $ty) -> Option<Self> {
                ($min..=$max).contains(&value).then_some(Self(value))
            }
            pub fn get(self) -> $ty {
                self.0
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let value = <$ty>::deserialize(d).map_err(|_| serde::de::Error::custom(FAIL))?;
                Self::new(value).ok_or_else(|| serde::de::Error::custom(FAIL))
            }
        }
    };
}

macro_rules! checked_text {
    ($(#[$meta:meta])* $name:ident, $check:expr, $($schema:tt)*) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, TS, JsonSchema)]
        #[serde(transparent)]
        #[ts(type = "string")]
        pub struct $name(#[schemars($($schema)*)] String);

        impl $name {
            pub fn new(text: impl Into<String>) -> Option<Self> {
                let text = text.into();
                let check: fn(&str) -> bool = $check;
                check(&text).then_some(Self(text))
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let text = String::deserialize(d).map_err(|_| serde::de::Error::custom(FAIL))?;
                Self::new(text).ok_or_else(|| serde::de::Error::custom(FAIL))
            }
        }
    };
}

fn is_header_token(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Name fragments that mark a header as credential-like (the desktop network recorder's
/// sensitive-name set): a route never sets one, so it cannot inject or replay a credential.
pub const SCREEN_TAB_ROUTE_SENSITIVE_HEADER_PARTS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "pwd",
    "auth",
    "session",
    "cookie",
    "apikey",
    "api-key",
    "api_key",
    "credential",
    "otp",
    "signature",
    "sig",
    "private",
    "csrf",
    "xsrf",
];

/// Whether a route may set this header (on a request or a fulfilled response).
pub fn screen_tab_route_header_allowed(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !SCREEN_TAB_ROUTE_FORBIDDEN_HEADERS.contains(&lower.as_str())
        && !lower.starts_with("proxy-")
        && !lower.starts_with("sec-")
        && !SCREEN_TAB_ROUTE_SENSITIVE_HEADER_PARTS
            .iter()
            .any(|part| lower.contains(part))
}

checked_text!(
    /// A browser profile id for open_with_profile: 1..=64 of A-Z, a-z, 0-9, _ and -.
    ScreenTabProfileId,
    |t| (1..=64).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
    length(min = 1, max = 64), regex(pattern = r"^[A-Za-z0-9_-]{1,64}$")
);

checked_text!(
    /// PDF page ranges such as "1-3, 5": digits, '-', ',' and spaces, at most 64 characters.
    ScreenTabPageRanges,
    |t| (1..=64).contains(&t.len()) && t.bytes().any(|b| b.is_ascii_digit()) && t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'-' | b',' | b' ')),
    length(min = 1, max = 64), regex(pattern = r"^[0-9, -]{1,64}$")
);

checked_text!(
    /// A route url glob (* spans anything, ? one character): 1..=512 characters, no control characters.
    ScreenTabRoutePattern,
    |t| (1..=SCREEN_TAB_ROUTE_PATTERN_MAX_CHARS).contains(&t.chars().count()) && !t.chars().any(char::is_control),
    length(min = 1, max = 512)
);

checked_text!(
    /// An HTTP header name (an RFC 9110 token of 1..=64 characters).
    ScreenTabHeaderName,
    is_header_token,
    length(min = 1, max = 64), regex(pattern = r"^[!#$%&'*+.^_\x60|~0-9A-Za-z-]{1,64}$")
);

checked_text!(
    /// An HTTP header value: at most 1024 characters, no control characters (so no CR or LF).
    ScreenTabHeaderValue,
    |t| t.chars().count() <= SCREEN_TAB_ROUTE_HEADER_VALUE_MAX_CHARS && !t.chars().any(char::is_control),
    length(max = 1024)
);

bounded_number!(
    /// waitForFunction timeout in milliseconds (0..=30000).
    ScreenTabFunctionWaitMs, u32, 0, 30_000
);
bounded_number!(
    /// waitForFunction polling interval in milliseconds (50..=2000).
    ScreenTabPollingMs, u32, 50, 2_000
);
bounded_number!(
    /// dom_settle: how long the DOM must stay unchanged, in milliseconds (20..=1000).
    ScreenTabDomQuietMs, u32, 20, 1_000
);
bounded_number!(
    /// dom_settle: how long a parsed page may keep changing before it counts as noisy, in milliseconds (50..=5000).
    ScreenTabDomCeilingMs, u32, 50, 5_000
);
bounded_number!(
    /// dom_settle: the longest wait in milliseconds (50..=10000).
    ScreenTabDomSettleMs, u32, 50, 10_000
);
bounded_number!(
    /// waitFor download timeout in milliseconds (0..=120000).
    ScreenTabDownloadWaitMs, u32, 0, 120_000
);
bounded_number!(
    /// Status of a fulfilled route response (200..=599).
    ScreenTabRouteStatus, u16, 200, 599
);
bounded_number!(
    /// How many matching requests a route handles before it removes itself (1..=1000).
    ScreenTabRouteTimes, u16, 1, 1_000
);
bounded_number!(
    /// How long a delay route holds a request in milliseconds (0..=10000).
    ScreenTabRouteDelayMs, u32, 0, 10_000
);
bounded_number!(
    /// Entries an exported HAR carries (1..=200).
    ScreenTabHarLimit, u16, 1, 200
);

/// A PDF scale in 0.1..=2 (CDP Page.printToPDF scale).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, TS, JsonSchema)]
#[serde(transparent)]
#[ts(type = "number")]
pub struct ScreenTabPdfScale(#[schemars(range(min = 0.1, max = 2.0))] f64);

impl Eq for ScreenTabPdfScale {}

impl ScreenTabPdfScale {
    pub fn new(value: f64) -> Option<Self> {
        (value.is_finite() && (0.1..=2.0).contains(&value)).then_some(Self(value))
    }
    pub fn get(self) -> f64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for ScreenTabPdfScale {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = f64::deserialize(d).map_err(|_| serde::de::Error::custom(FAIL))?;
        Self::new(value).ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

/// Paper size of a printed PDF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabPaper {
    Letter,
    Legal,
    A4,
    A3,
    Tabloid,
}

/// Options of tab.pdf(); all optional. Header, footer, tagged PDF and outline are always off.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabPdfOptions {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub landscape: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub print_background: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenTabPdfScale")]
    pub scale: Option<ScreenTabPdfScale>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenTabPaper")]
    pub paper: Option<ScreenTabPaper>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenTabPageRanges")]
    pub page_ranges: Option<ScreenTabPageRanges>,
}

/// Filters for tab.exportHar(): a substring of the (redacted) url and the newest entries kept.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabHarQuery {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayShortText")]
    pub url: Option<ScreenRelayShortText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenTabHarLimit")]
    pub limit: Option<ScreenTabHarLimit>,
}

/// One header a route sets on a request or puts in a fulfilled response. Credential, cookie
/// and transport headers are refused ([screen_tab_route_header_allowed]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabRouteHeader {
    pub name: ScreenTabHeaderName,
    pub value: ScreenTabHeaderValue,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RouteHeaderFields {
    name: ScreenTabHeaderName,
    value: ScreenTabHeaderValue,
}

impl ScreenTabRouteHeader {
    pub fn new(name: ScreenTabHeaderName, value: ScreenTabHeaderValue) -> Option<Self> {
        screen_tab_route_header_allowed(name.as_str()).then_some(Self { name, value })
    }
}

impl<'de> Deserialize<'de> for ScreenTabRouteHeader {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let f = RouteHeaderFields::deserialize(d)?;
        Self::new(f.name, f.value).ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

/// The network error an aborted route answers with (CDP Network.ErrorReason).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabRouteErrorReason {
    Failed,
    Aborted,
    TimedOut,
    AccessDenied,
    ConnectionClosed,
    ConnectionReset,
    ConnectionRefused,
    ConnectionAborted,
    ConnectionFailed,
    NameNotResolved,
    InternetDisconnected,
    AddressUnreachable,
    BlockedByClient,
    BlockedByResponse,
}

/// What a route does with a matching request. The url is never rewritten, so every continued
/// request still passes the desktop's egress checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScreenTabRouteAction {
    /// Fail the request with a network error (default failed).
    Abort {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabRouteErrorReason")]
        error_reason: Option<ScreenTabRouteErrorReason>,
    },
    /// Answer with a mock response; the request never reaches the network.
    Fulfill {
        status: ScreenTabRouteStatus,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<ScreenTabRouteHeader>", length(max = 16))]
        headers: Option<Vec<ScreenTabRouteHeader>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayText")]
        body: Option<ScreenRelayText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayShortText")]
        content_type: Option<ScreenRelayShortText>,
    },
    /// Let the request go on, optionally with headers set or removed.
    Continue {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<ScreenTabRouteHeader>", length(max = 16))]
        set_headers: Option<Vec<ScreenTabRouteHeader>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<ScreenTabHeaderName>", length(max = 16))]
        remove_headers: Option<Vec<ScreenTabHeaderName>>,
    },
    /// Hold the request for ms, then let it go on unchanged.
    Delay { ms: ScreenTabRouteDelayMs },
}

impl ScreenTabRouteAction {
    fn bounded(&self) -> bool {
        let headers_ok = |list: &Option<Vec<ScreenTabRouteHeader>>| {
            list.as_ref()
                .is_none_or(|l| l.len() <= SCREEN_TAB_ROUTE_HEADERS_MAX)
        };
        match self {
            Self::Abort { .. } | Self::Delay { .. } => true,
            Self::Fulfill { headers, .. } => headers_ok(headers),
            // Removals follow the same rule as sets: Origin, Referer, Sec-* and credential headers stay.
            Self::Continue {
                set_headers,
                remove_headers,
            } => {
                headers_ok(set_headers)
                    && remove_headers.as_ref().is_none_or(|l| {
                        l.len() <= SCREEN_TAB_ROUTE_HEADERS_MAX
                            && l.iter()
                                .all(|name| screen_tab_route_header_allowed(name.as_str()))
                    })
            }
        }
    }
}

/// One route: a url glob, what to do with a match, and optionally how many matches it handles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabRouteSpec {
    pub pattern: ScreenTabRoutePattern,
    pub action: ScreenTabRouteAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenTabRouteTimes")]
    pub times: Option<ScreenTabRouteTimes>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RouteSpecFields {
    pattern: ScreenTabRoutePattern,
    action: ScreenTabRouteAction,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    times: Option<ScreenTabRouteTimes>,
}

impl ScreenTabRouteSpec {
    /// The route when its header lists hold at most 16 entries.
    pub fn new(value: Self) -> Option<Self> {
        value.action.bounded().then_some(value)
    }
}

impl<'de> Deserialize<'de> for ScreenTabRouteSpec {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let f = RouteSpecFields::deserialize(d)?;
        Self::new(Self {
            pattern: f.pattern,
            action: f.action,
            times: f.times,
        })
        .ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

/// Which profile a new agent tab opens in. incognito: true (alone) is the in-memory profile; a
/// profileId names a persistent one. At least one is required, and both together are refused.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabProfile {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenTabProfileId")]
    pub profile_id: Option<ScreenTabProfileId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub incognito: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProfileFields {
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    profile_id: Option<ScreenTabProfileId>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    incognito: Option<bool>,
}

impl ScreenTabProfile {
    /// The choice when it names exactly one profile: a profileId (incognito absent or false) or
    /// incognito: true alone.
    pub fn new(value: Self) -> Option<Self> {
        let ok = matches!(
            (&value.profile_id, value.incognito),
            (None, Some(true)) | (Some(_), None | Some(false))
        );
        ok.then_some(value)
    }

    /// The renderer's profile id: "incognito" for the in-memory profile.
    pub fn renderer_profile_id(&self) -> &str {
        match (&self.profile_id, self.incognito) {
            (_, Some(true)) | (None, _) => "incognito",
            (Some(id), _) => id.as_str(),
        }
    }
}

impl<'de> Deserialize<'de> for ScreenTabProfile {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let f = ProfileFields::deserialize(d)?;
        Self::new(Self {
            profile_id: f.profile_id,
            incognito: f.incognito,
        })
        .ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

#[cfg(test)]
#[path = "leapfrog_tests.rs"]
mod tests;
