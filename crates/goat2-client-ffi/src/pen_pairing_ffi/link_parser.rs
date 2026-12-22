//! Canonical pairing link / Pen QR v1-v2 / direct URL / manual code parser UniFFI export (`R-17C`).
//!
//! Wraps `goat2_mobile_transport::pen::wire::{decode_pairing_qr, compiled_relays, PAIR_QR_MIN_BYTES}`
//! and `goat2_client_core::routing::is_valid_pen_node_id` behind one panic-free, zero-secret-echo
//! UniFFI function so iOS (`PairingLinkParser.swift`) and Android (`PairingLinkParser.kt`)
//! share one authoritative parser.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_client_core::links::is_https_pen_route;
use goat2_client_core::routing::is_valid_pen_node_id;
use goat2_mobile_transport::pen::identity::encode_b64url;
use goat2_mobile_transport::pen::wire::{
    ChannelTag, PairingQr, PairingQrError, compiled_relays, decode_pairing_qr,
    is_allowed_qr_direct_ip,
};
use serde::{Deserialize, Serialize};
use url::{Host, Url};
use zeroize::{Zeroize, Zeroizing};

use super::service::guard;
use super::{PenServiceError, codes};

/// Schema version emitted by `parse_pairing_link_json`.
pub const PAIRING_LINK_SCHEMA_VERSION: i32 = 1;

/// Maximum accepted raw UTF-8 byte length before trimming (matches `MAX_DEEP_LINK_URL_BYTES`).
pub const MAX_PAIRING_LINK_BYTES: usize = 4_096;

/// Minimum base64url length that unambiguously signals an attempted binary Pen QR envelope
/// (a valid 88-byte v1/v2 QR is >= 118 unpadded base64url chars; 110 catches truncated QR attempts).
const BINARY_QR_ATTEMPT_MIN_B64_LEN: usize = 110;
const MANUAL_CODE_MIN_LEN: usize = 6;
const MANUAL_CODE_MAX_LEN: usize = 256;

const DEFAULT_APP_SCHEMES: &[&str] = &[
    "goat2",
    "goat2-dev",
    "goat2-preview",
    "goat2-native",
    "goat2-native-dev",
    "goat",
    "goat-dev",
    "goat-preview",
    "t3code",
    "t3code-dev",
    "t3code-preview",
];

const DANGEROUS_SCHEMES: &[&str] = &[
    "javascript",
    "data",
    "vbscript",
    "file",
    "blob",
    "about",
    "tel",
    "mailto",
    "filesystem",
];

const BLOCKED_APPROVAL_ROUTES: &[&str] = &["approve", "mesh-join", "web-login"];

/// Structured error codes returned via `PenServiceError::Failed { code, detail }`.
/// Messages are always constant text and NEVER echo raw URLs, tokens, hosts, or secrets.
pub mod link_codes {
    pub const EMPTY: &str = "ERR_PAIRING_EMPTY";
    pub const TOO_LONG: &str = "ERR_PAIRING_TOO_LONG";
    pub const CONTROL_CHARS: &str = "ERR_PAIRING_CONTROL_CHARS";
    pub const APPROVAL_FORBIDDEN: &str = "ERR_PAIRING_APPROVAL_FORBIDDEN";
    pub const UNSUPPORTED_SCHEME: &str = "ERR_PAIRING_UNSUPPORTED_SCHEME";
    pub const UNSUPPORTED_ROUTE: &str = "ERR_PAIRING_UNSUPPORTED_ROUTE";
    pub const USERINFO_FORBIDDEN: &str = "ERR_PAIRING_USERINFO_FORBIDDEN";
    pub const CLEARTEXT_HTTP_FORBIDDEN: &str = "ERR_PAIRING_CLEARTEXT_HTTP_FORBIDDEN";
    pub const NESTED_REDIRECT: &str = "ERR_PAIRING_NESTED_REDIRECT";
    pub const MISSING_PARAMS: &str = "ERR_PAIRING_MISSING_PARAMS";
    pub const MALFORMED_URL: &str = "ERR_PAIRING_MALFORMED_URL";
    pub const MALFORMED_PEN: &str = "ERR_PAIRING_MALFORMED_PEN";
    pub const INVALID_CODE: &str = "ERR_PAIRING_INVALID_CODE";
    pub const QR_EXPIRED: &str = "ERR_PAIRING_QR_EXPIRED";
    pub const QR_RELAY_NOT_ALLOWED: &str = "ERR_PAIRING_QR_RELAY_NOT_ALLOWED";
    pub const QR_INVALID: &str = "ERR_PAIRING_QR_INVALID";
    pub const UNTRUSTED_HOST: &str = "ERR_PAIRING_UNTRUSTED_HOST";
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ParsePairingLinkOptions {
    /// Explicit compiled relay allowlist. When present and empty (`[]`), fails closed on every relay.
    compiled_relays: Option<Vec<String>>,
    /// Channel (`"release"`, `"preview"`, `"dev"`) used when `compiledRelays` is omitted.
    channel: Option<String>,
    /// Deterministic UTC epoch seconds for QR expiry check. Defaults to wall-clock UTC seconds.
    now_unix_seconds: Option<i64>,
    /// Optional override of accepted custom app URL schemes.
    accepted_schemes: Option<Vec<String>>,
    /// When `true`, allows decoding a bare un-schemed base64url binary Pen QR string directly.
    allow_raw_qr_base64: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum RouteKind {
    PenRelay,
    DirectLan,
    TailscaleDirect,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PenQrPayloadJson {
    version: u8,
    node_id: String,
    server_noise_pub_b64: String,
    secret_b64: String,
    expires_at_unix_seconds: u32,
    relays: Vec<String>,
    direct: Vec<String>,
}

impl Drop for PenQrPayloadJson {
    fn drop(&mut self) {
        self.secret_b64.zeroize();
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ParsedPairingLinkJson {
    schema_version: i32,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    scheme: Option<String>,
    route_kind: RouteKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pen_qr: Option<PenQrPayloadJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unwrapped_from_scheme: Option<String>,
}

impl Drop for ParsedPairingLinkJson {
    fn drop(&mut self) {
        if let Some(ref mut target) = self.target_url {
            target.zeroize();
        }
        if let Some(ref mut token) = self.token {
            token.zeroize();
        }
        if let Some(ref mut code) = self.code {
            code.zeroize();
        }
    }
}

struct ZeroizingQr(PairingQr);

impl Drop for ZeroizingQr {
    fn drop(&mut self) {
        self.0.secret.zeroize();
    }
}

struct ZeroizingParams(HashMap<String, String>);

impl Drop for ZeroizingParams {
    fn drop(&mut self) {
        for v in self.0.values_mut() {
            v.zeroize();
        }
    }
}

struct ParseContext {
    compiled_relays: Vec<String>,
    now_seconds: u64,
    accepted_schemes: HashSet<String>,
    allow_raw_qr_base64: bool,
}

/// Parse and validate any pairing input (Pen QR v1/v2 link on an app scheme or a GOAT HTTPS host, token/redirect URI,
/// direct HTTPS or private/Tailscale HTTP host URL, or manual code) into canonical JSON.
#[uniffi::export]
pub fn parse_pairing_link_json(
    raw_input: String,
    options_json: Option<String>,
) -> Result<String, PenServiceError> {
    let raw_input = Zeroizing::new(raw_input);
    guard(None, || {
        let ctx = build_context(options_json.as_deref())?;
        let parsed = parse_pairing_input(&raw_input, &ctx)?;
        serde_json::to_string(&parsed)
            .map_err(|_| PenServiceError::new(codes::RS_FAULT, "pairing serialization failed"))
    })
}

fn build_context(options_json: Option<&str>) -> Result<ParseContext, PenServiceError> {
    let opts: ParsePairingLinkOptions = match options_json.map(str::trim).filter(|s| !s.is_empty())
    {
        None => ParsePairingLinkOptions::default(),
        Some(raw) => {
            let val: serde_json::Value = serde_json::from_str(raw).map_err(|_| {
                PenServiceError::new(
                    codes::INVALID_ARGUMENT,
                    "invalid pairing parser options JSON",
                )
            })?;
            if !val.is_object() {
                return Err(PenServiceError::new(
                    codes::INVALID_ARGUMENT,
                    "pairing parser options must be a JSON object",
                ));
            }
            serde_json::from_value(val).map_err(|_| {
                PenServiceError::new(codes::INVALID_ARGUMENT, "invalid pairing parser options")
            })?
        }
    };

    let channel_norm = opts
        .channel
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase());
    let channel = match channel_norm.as_deref() {
        None | Some("") | Some("release") | Some("preview") => ChannelTag::Release,
        Some("dev") => ChannelTag::Dev,
        Some(_) => {
            return Err(PenServiceError::new(
                codes::INVALID_ARGUMENT,
                "unsupported pen channel option",
            ));
        }
    };

    let compiled = opts
        .compiled_relays
        .unwrap_or_else(|| compiled_relays(channel));

    let now_seconds = match opts.now_unix_seconds {
        Some(v) if v < 0 => {
            return Err(PenServiceError::new(
                codes::INVALID_ARGUMENT,
                "nowUnixSeconds must be non-negative",
            ));
        }
        Some(v) => v as u64,
        None => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(u64::MAX),
    };

    let accepted_schemes: HashSet<String> = match opts.accepted_schemes {
        Some(custom) => custom
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| {
                !s.is_empty()
                    && s != "http"
                    && s != "https"
                    && s != "goat2-approve"
                    && !DANGEROUS_SCHEMES.contains(&s.as_str())
            })
            .collect(),
        None => DEFAULT_APP_SCHEMES.iter().map(|&s| s.to_owned()).collect(),
    };

    Ok(ParseContext {
        compiled_relays: compiled,
        now_seconds,
        accepted_schemes,
        allow_raw_qr_base64: opts.allow_raw_qr_base64.unwrap_or(false),
    })
}

fn parse_pairing_input(
    raw: &str,
    ctx: &ParseContext,
) -> Result<ParsedPairingLinkJson, PenServiceError> {
    if raw.len() > MAX_PAIRING_LINK_BYTES {
        return Err(PenServiceError::new(
            link_codes::TOO_LONG,
            "pairing input exceeds maximum allowed length",
        ));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PenServiceError::new(
            link_codes::EMPTY,
            "pairing input cannot be empty",
        ));
    }
    if has_forbidden_controls_or_backslash(raw) {
        return Err(PenServiceError::new(
            link_codes::CONTROL_CHARS,
            "pairing input contains disallowed control or escape characters",
        ));
    }

    if trimmed.contains("://") {
        return parse_uri(trimmed, ctx, true, None);
    }

    // Reject bare schemes like `goat2-approve:...`, `javascript:...`, `file:...`, `data:...`
    // even when whitespace appears after the colon (e.g. `javascript: alert(1)`).
    if let Some(colon) = trimmed.find(':') {
        let prefix = &trimmed[..colon];
        if !prefix.is_empty() && !prefix.contains(char::is_whitespace) {
            let scheme = prefix.to_ascii_lowercase();
            if scheme == "goat2-approve" {
                return Err(PenServiceError::new(
                    link_codes::APPROVAL_FORBIDDEN,
                    "external approval links are forbidden",
                ));
            }
            if DANGEROUS_SCHEMES.contains(&scheme.as_str()) {
                return Err(PenServiceError::new(
                    link_codes::UNSUPPORTED_SCHEME,
                    "unsupported pairing URL scheme",
                ));
            }
        }
    }

    if ctx.allow_raw_qr_base64
        && trimmed.len() >= BINARY_QR_ATTEMPT_MIN_B64_LEN
        && is_safe_base64url_chars(trimmed)
    {
        let qr = decode_binary_qr(trimmed, ctx)?;
        return Ok(build_pen_qr_output(qr, None));
    }

    parse_manual_code(trimmed)
}

fn parse_uri(
    raw_uri: &str,
    ctx: &ParseContext,
    allow_nested_unwrap: bool,
    unwrapped_from_scheme: Option<String>,
) -> Result<ParsedPairingLinkJson, PenServiceError> {
    if raw_uri.len() > MAX_PAIRING_LINK_BYTES {
        return Err(PenServiceError::new(
            link_codes::TOO_LONG,
            "pairing URL exceeds maximum allowed length",
        ));
    }
    if has_forbidden_controls_or_backslash(raw_uri) {
        return Err(PenServiceError::new(
            link_codes::CONTROL_CHARS,
            "pairing URL contains disallowed control or escape characters",
        ));
    }

    let parsed = Url::parse(raw_uri)
        .map_err(|_| PenServiceError::new(link_codes::MALFORMED_URL, "malformed pairing URL"))?;
    let scheme = parsed.scheme().to_ascii_lowercase();

    if scheme == "goat2-approve" {
        return Err(PenServiceError::new(
            link_codes::APPROVAL_FORBIDDEN,
            "external approval links are forbidden",
        ));
    }
    if DANGEROUS_SCHEMES.contains(&scheme.as_str()) {
        return Err(PenServiceError::new(
            link_codes::UNSUPPORTED_SCHEME,
            "unsupported pairing URL scheme",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || raw_authority_has_at(raw_uri)
    {
        return Err(PenServiceError::new(
            link_codes::USERINFO_FORBIDDEN,
            "pairing URL must not contain embedded credentials",
        ));
    }
    check_path_traversal(raw_uri)?;

    let query_params = ZeroizingParams(parse_kv_params(parsed.query()));
    let fragment_params = ZeroizingParams(parse_kv_params(parsed.fragment()));

    if ctx.accepted_schemes.contains(&scheme) {
        if !allow_nested_unwrap {
            return Err(PenServiceError::new(
                link_codes::NESTED_REDIRECT,
                "nested pairing URL redirects are not allowed",
            ));
        }
        return parse_custom_app_uri(
            raw_uri,
            &parsed,
            &scheme,
            &query_params.0,
            &fragment_params.0,
            ctx,
        );
    }

    if scheme == "https" || scheme == "http" {
        return parse_http_direct_uri(
            raw_uri,
            &parsed,
            &scheme,
            &query_params.0,
            &fragment_params.0,
            unwrapped_from_scheme,
            ctx,
        );
    }

    Err(PenServiceError::new(
        link_codes::UNSUPPORTED_SCHEME,
        "unsupported pairing URL scheme",
    ))
}

fn parse_custom_app_uri(
    raw_uri: &str,
    parsed: &Url,
    scheme: &str,
    query_params: &HashMap<String, String>,
    fragment_params: &HashMap<String, String>,
    ctx: &ParseContext,
) -> Result<ParsedPairingLinkJson, PenServiceError> {
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let trimmed_path = parsed.path().trim_matches('/').to_ascii_lowercase();
    let first_seg = trimmed_path.split('/').next().unwrap_or_default();

    if BLOCKED_APPROVAL_ROUTES.contains(&host.as_str())
        || BLOCKED_APPROVAL_ROUTES.contains(&first_seg)
    {
        return Err(PenServiceError::new(
            link_codes::APPROVAL_FORBIDDEN,
            "external approval links are forbidden",
        ));
    }
    let is_pair_route = host == "pair" || (host.is_empty() && trimmed_path == "pair");
    if !is_pair_route {
        return Err(PenServiceError::new(
            link_codes::UNSUPPORTED_ROUTE,
            "unsupported pairing link route; expected pair",
        ));
    }

    // Depth-1 unwrap of `url=` target parameter with strict re-validation.
    if let Some(nested_raw) = query_params
        .get("url")
        .or_else(|| fragment_params.get("url"))
        .map(String::as_str)
    {
        let nested_trimmed = nested_raw.trim();
        if nested_trimmed.is_empty() {
            return Err(PenServiceError::new(
                link_codes::MISSING_PARAMS,
                "pairing link url parameter is empty",
            ));
        }
        let mut unwrapped = parse_uri(nested_trimmed, ctx, false, Some(scheme.to_owned()))?;
        if unwrapped.pen_qr.is_none() && unwrapped.token.is_none() {
            let outer_token = lookup_param(fragment_params, query_params, &["token", "code"]);
            if let Some(tok) = outer_token {
                unwrapped.token = Some(tok);
            }
        }
        return Ok(unwrapped);
    }

    // `pen` (or `p`) parameter: binary Pen QR v1/v2 or short symbolic Pen token.
    let pen_entry = query_params
        .get("pen")
        .or_else(|| query_params.get("p"))
        .or_else(|| fragment_params.get("pen"))
        .or_else(|| fragment_params.get("p"));
    if let Some(raw_pen) = pen_entry {
        let pen = raw_pen.trim();
        if pen.is_empty() {
            return Err(PenServiceError::new(
                link_codes::MISSING_PARAMS,
                "pairing link pen parameter is empty",
            ));
        }
        if !is_safe_base64url_chars(pen) {
            return Err(PenServiceError::new(
                link_codes::MALFORMED_PEN,
                "pairing link pen payload contains invalid characters",
            ));
        }
        if pen.len() >= BINARY_QR_ATTEMPT_MIN_B64_LEN {
            let qr = decode_binary_qr(pen, ctx)?;
            return Ok(build_pen_qr_output(qr, Some(scheme.to_owned())));
        }
        let route_kind = classify_route_param(
            query_params
                .get("route")
                .or_else(|| fragment_params.get("route"))
                .map(String::as_str),
        );
        return Ok(ParsedPairingLinkJson {
            schema_version: PAIRING_LINK_SCHEMA_VERSION,
            kind: "pen_token_link",
            scheme: Some(scheme.to_owned()),
            route_kind,
            pen_qr: None,
            target_url: Some(raw_uri.to_owned()),
            host_origin: None,
            token: Some(pen.to_owned()),
            code: None,
            unwrapped_from_scheme: None,
        });
    }

    if let Some(token) = lookup_param(fragment_params, query_params, &["token", "code"]) {
        let route_kind = classify_route_param(
            query_params
                .get("route")
                .or_else(|| fragment_params.get("route"))
                .map(String::as_str),
        );
        return Ok(ParsedPairingLinkJson {
            schema_version: PAIRING_LINK_SCHEMA_VERSION,
            kind: "pen_token_link",
            scheme: Some(scheme.to_owned()),
            route_kind,
            pen_qr: None,
            target_url: Some(raw_uri.to_owned()),
            host_origin: None,
            token: Some(token),
            code: None,
            unwrapped_from_scheme: None,
        });
    }

    Err(PenServiceError::new(
        link_codes::MISSING_PARAMS,
        "pairing link is missing a valid pen payload, target url, or token",
    ))
}

fn parse_http_direct_uri(
    raw_uri: &str,
    parsed: &Url,
    scheme: &str,
    query_params: &HashMap<String, String>,
    fragment_params: &HashMap<String, String>,
    unwrapped_from_scheme: Option<String>,
    ctx: &ParseContext,
) -> Result<ParsedPairingLinkJson, PenServiceError> {
    if let Some(pen) = query_params.get("pen")
        && scheme == "https"
        && is_https_pen_route(parsed.host_str().unwrap_or_default(), parsed.path())
    {
        if parsed.port().is_some() {
            return Err(PenServiceError::new(
                link_codes::UNTRUSTED_HOST,
                "custom ports are forbidden on https pairing links",
            ));
        }
        let is_repeated = parsed.query_pairs().filter(|(k, _)| k == "pen").count() > 1;
        let qr = decode_https_pen(pen, is_repeated, ctx)?;
        let mut output = build_pen_qr_output(qr, Some(scheme.to_owned()));
        output.unwrapped_from_scheme = unwrapped_from_scheme;
        return Ok(output);
    }

    let host = parsed.host().ok_or_else(|| {
        PenServiceError::new(link_codes::MALFORMED_URL, "pairing URL is missing a host")
    })?;
    let route_kind = classify_http_host(&host);
    if scheme == "http" && route_kind == RouteKind::PenRelay {
        return Err(PenServiceError::new(
            link_codes::CLEARTEXT_HTTP_FORBIDDEN,
            "cleartext HTTP pairing is only allowed for localhost, private LAN, or Tailscale hosts",
        ));
    }

    let host_str = match host {
        Host::Domain(d) => d.to_ascii_lowercase(),
        Host::Ipv4(ip) => ip.to_string(),
        Host::Ipv6(ip) => format!("[{ip}]"),
    };
    let port_part = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
    let host_origin = format!("{scheme}://{host_str}{port_part}");
    let token = lookup_param(fragment_params, query_params, &["token", "code"]);

    Ok(ParsedPairingLinkJson {
        schema_version: PAIRING_LINK_SCHEMA_VERSION,
        kind: "direct_host_url",
        scheme: Some(scheme.to_owned()),
        route_kind,
        pen_qr: None,
        target_url: Some(raw_uri.to_owned()),
        host_origin: Some(host_origin),
        token,
        code: None,
        unwrapped_from_scheme,
    })
}

/// The `pen` of a GOAT web pairing link is always a whole Pen QR: short symbolic tokens exist on app schemes only.
fn decode_https_pen(
    pen: &str,
    is_repeated: bool,
    ctx: &ParseContext,
) -> Result<ZeroizingQr, PenServiceError> {
    if pen.trim().is_empty() {
        return Err(PenServiceError::new(
            link_codes::MISSING_PARAMS,
            "pairing link pen parameter is empty",
        ));
    }
    if is_repeated || !is_safe_base64url_chars(pen) {
        return Err(PenServiceError::new(
            link_codes::MALFORMED_PEN,
            "pairing link needs one valid pen payload",
        ));
    }
    decode_binary_qr(pen, ctx)
}

fn decode_binary_qr(pen_b64: &str, ctx: &ParseContext) -> Result<ZeroizingQr, PenServiceError> {
    let bytes = URL_SAFE_NO_PAD.decode(pen_b64).map_err(|_| {
        PenServiceError::new(
            link_codes::QR_INVALID,
            "pairing QR payload is not valid base64url",
        )
    })?;
    let bytes = Zeroizing::new(bytes);
    decode_qr_bytes(&bytes, ctx)
}

fn decode_qr_bytes(bytes: &[u8], ctx: &ParseContext) -> Result<ZeroizingQr, PenServiceError> {
    let relay_refs: Vec<&str> = ctx.compiled_relays.iter().map(String::as_str).collect();
    let qr =
        ZeroizingQr(decode_pairing_qr(bytes, &relay_refs, ctx.now_seconds).map_err(map_qr_error)?);
    if !is_valid_pen_node_id(&qr.0.node_id) {
        return Err(PenServiceError::new(
            link_codes::QR_INVALID,
            "pairing QR contains an invalid node identifier",
        ));
    }
    Ok(qr)
}

fn map_qr_error(err: PairingQrError) -> PenServiceError {
    let PairingQrError::Rejected { code, .. } = err;
    match code {
        "expired" => PenServiceError::new(
            link_codes::QR_EXPIRED,
            "pairing QR has expired; generate a fresh QR on your host",
        ),
        "relay-not-allowed" => PenServiceError::new(
            link_codes::QR_RELAY_NOT_ALLOWED,
            "pairing QR relay is not on the compiled allowlist",
        ),
        _ => PenServiceError::new(link_codes::QR_INVALID, "invalid pairing QR payload"),
    }
}

fn build_pen_qr_output(mut qr: ZeroizingQr, scheme: Option<String>) -> ParsedPairingLinkJson {
    let route_kind = infer_qr_route_kind(&qr.0.direct);
    let server_noise_pub_b64 = encode_b64url(&qr.0.server_noise_pub);
    let secret_b64 = encode_b64url(&qr.0.secret);
    qr.0.secret.zeroize();
    let version = qr.0.version;
    let node_id = std::mem::take(&mut qr.0.node_id);
    let expires_at_unix_seconds = qr.0.expires_at;
    let relays = std::mem::take(&mut qr.0.relays);
    let direct = std::mem::take(&mut qr.0.direct);
    ParsedPairingLinkJson {
        schema_version: PAIRING_LINK_SCHEMA_VERSION,
        kind: "pen_qr",
        scheme,
        route_kind,
        pen_qr: Some(PenQrPayloadJson {
            version,
            node_id,
            server_noise_pub_b64,
            secret_b64,
            expires_at_unix_seconds,
            relays,
            direct,
        }),
        target_url: None,
        host_origin: None,
        token: None,
        code: None,
        unwrapped_from_scheme: None,
    }
}

fn infer_qr_route_kind(direct: &[String]) -> RouteKind {
    if direct
        .iter()
        .any(|addr| addr.starts_with("100.") || addr.starts_with("[fd7a:115c:a1e0:"))
    {
        RouteKind::TailscaleDirect
    } else if !direct.is_empty() {
        RouteKind::DirectLan
    } else {
        RouteKind::PenRelay
    }
}

fn parse_manual_code(trimmed: &str) -> Result<ParsedPairingLinkJson, PenServiceError> {
    let compact: String = trimmed.chars().filter(|&c| c != ' ').collect();
    if !(MANUAL_CODE_MIN_LEN..=MANUAL_CODE_MAX_LEN).contains(&compact.len())
        || !compact
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(PenServiceError::new(
            link_codes::INVALID_CODE,
            "enter a valid pairing link, QR code, or manual pairing code",
        ));
    }
    Ok(ParsedPairingLinkJson {
        schema_version: PAIRING_LINK_SCHEMA_VERSION,
        kind: "manual_code",
        scheme: None,
        route_kind: RouteKind::PenRelay,
        pen_qr: None,
        target_url: None,
        host_origin: None,
        token: None,
        code: Some(compact),
        unwrapped_from_scheme: None,
    })
}

fn classify_http_host(host: &Host<&str>) -> RouteKind {
    match host {
        Host::Ipv4(v4) => classify_ipv4(*v4),
        Host::Ipv6(v6) => classify_ipv6(*v6),
        Host::Domain(domain) => {
            let lower = domain.to_ascii_lowercase();
            if lower == "localhost" {
                RouteKind::DirectLan
            } else if is_valid_sub_domain(&lower, ".ts.net") {
                RouteKind::TailscaleDirect
            } else if is_valid_sub_domain(&lower, ".local") {
                RouteKind::DirectLan
            } else {
                RouteKind::PenRelay
            }
        }
    }
}

fn is_valid_sub_domain(lower: &str, suffix: &str) -> bool {
    let Some(prefix) = lower.strip_suffix(suffix) else {
        return false;
    };
    if prefix.is_empty() || lower.len() > 253 {
        return false;
    }
    prefix.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn raw_authority_has_at(raw_uri: &str) -> bool {
    let Some((_, after_scheme)) = raw_uri.split_once("://") else {
        return false;
    };
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    authority.contains('@')
}

fn classify_ipv4(ip: Ipv4Addr) -> RouteKind {
    let [a, b, _, _] = ip.octets();
    if a == 100 && (64..=127).contains(&b) {
        RouteKind::TailscaleDirect
    } else if ip.is_loopback() || is_allowed_qr_direct_ip(IpAddr::V4(ip)) {
        RouteKind::DirectLan
    } else {
        RouteKind::PenRelay
    }
}

fn classify_ipv6(ip: Ipv6Addr) -> RouteKind {
    // Reject IPv4-mapped IPv6 (`::ffff:10.0.0.1`) so it cannot sneak past IPv4 checks.
    if ip.to_ipv4_mapped().is_some() {
        return RouteKind::PenRelay;
    }
    if ip.is_loopback() {
        return RouteKind::DirectLan;
    }
    let segs = ip.segments();
    if segs[0] == 0xfd7a && segs[1] == 0x115c && segs[2] == 0xa1e0 {
        RouteKind::TailscaleDirect
    } else if is_allowed_qr_direct_ip(IpAddr::V6(ip)) {
        RouteKind::DirectLan
    } else {
        RouteKind::PenRelay
    }
}

fn classify_route_param(route: Option<&str>) -> RouteKind {
    match route.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("tailscale" | "ts") => RouteKind::TailscaleDirect,
        Some("lan" | "direct" | "direct_lan") => RouteKind::DirectLan,
        _ => RouteKind::PenRelay,
    }
}

fn is_safe_base64url_chars(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn has_forbidden_controls_or_backslash(s: &str) -> bool {
    if s.chars().any(|c| c.is_control() || c == '\\') {
        return true;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'%'
            && let Some(decoded) = decode_hex_pair(bytes[i + 1], bytes[i + 2])
            && (decoded < 0x20 || decoded == 0x7F || decoded == b'\\')
        {
            return true;
        }
        i += 1;
    }
    false
}

fn check_path_traversal(raw_uri: &str) -> Result<(), PenServiceError> {
    let Some(after_scheme) = raw_uri.split_once("://").map(|(_, rest)| rest) else {
        return Ok(());
    };
    let before_query = after_scheme.split(['?', '#']).next().unwrap_or_default();
    for seg in before_query.split('/').skip(1) {
        if seg.is_empty() {
            continue;
        }
        let decoded = percent_decode_literal_plus(seg).ok_or_else(|| {
            PenServiceError::new(link_codes::MALFORMED_URL, "malformed percent encoding")
        })?;
        if decoded == "." || decoded == ".." || decoded.contains('/') || decoded.contains('\\') {
            return Err(PenServiceError::new(
                link_codes::MALFORMED_URL,
                "pairing URL contains disallowed path traversal",
            ));
        }
    }
    Ok(())
}

fn parse_kv_params(raw: Option<&str>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(raw) = raw else { return out };
    if raw.is_empty() {
        return out;
    }
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k_raw, v_raw) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        let key = percent_decode_literal_plus(k_raw).unwrap_or_else(|| k_raw.to_owned());
        let val = percent_decode_literal_plus(v_raw).unwrap_or_else(|| v_raw.to_owned());
        if !key.is_empty() {
            out.entry(key).or_insert(val);
        }
    }
    out
}

fn lookup_param(
    primary: &HashMap<String, String>,
    secondary: &HashMap<String, String>,
    keys: &[&str],
) -> Option<String> {
    for &key in keys {
        if let Some(val) = primary.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            return Some(val.to_owned());
        }
    }
    for &key in keys {
        if let Some(val) = secondary
            .get(key)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return Some(val.to_owned());
        }
    }
    None
}

/// Percent-decodes UTF-8 bytes while preserving literal `+` (critical for tokens and fragments).
fn percent_decode_literal_plus(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let val = decode_hex_pair(bytes[i + 1], bytes[i + 2])?;
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn decode_hex_pair(hi: u8, lo: u8) -> Option<u8> {
    Some((hex_nibble(hi)? << 4) | hex_nibble(lo)?)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
#[path = "link_parser_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "link_parser_port_tests.rs"]
mod port_tests;
