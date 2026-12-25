//! In-app approval QR codes (`goat2-approve:`): strict payload parsing and the byte transcripts the phone signs.
//!
//! One implementation of `packages/shared/src/qrApproval.ts`, iOS `QrApprovalScanClassifier.swift` /
//! `QrApprovalCrypto.swift` and Android `ApproveQrParser.kt` / `QrApprovalTranscripts.kt`. The transcripts must stay
//! byte-for-byte equal to what the host verifies (`crates/goat2-host-mesh/src/qr_crypto.rs`).
//!
//! Only the in-app scanner calls this. The same payloads arriving as an OS deep link stay blocked by
//! [`super::parse_deep_link`].

use thiserror::Error;

use super::parser::{MAX_DEEP_LINK_URL_BYTES, decode_hex_pair};

const SCHEME: &str = "goat2-approve:";
const MESH_PATH: &str = "mesh/v1";
const WEB_PATH: &str = "web/v1";
const MESH_KEYS: &[&str] = &["c", "p", "m", "a", "r", "e"];
const WEB_KEYS: &[&str] = &["s", "n", "p", "o", "e"];

/// Longest remaining lifetime a scanned mesh-join QR may claim (120 s plus 5 s of clock skew).
pub const MESH_JOIN_QR_MAX_PARSE_TTL_SEC: u64 = 125;
/// Longest remaining lifetime a scanned temporary-web QR may claim (60 s plus 5 s of clock skew).
pub const TEMP_WEB_QR_MAX_PARSE_TTL_SEC: u64 = 65;
/// The only web origins a temporary login may name.
pub const TEMP_WEB_ALLOWED_ORIGINS: &[&str] =
    &["https://app.trygoat.ai", "https://nightly.app.trygoat.ai"];
/// The one scope a temporary web grant carries.
pub const TEMP_WEB_SESSION_SCOPE: &str = "temporary_web_session";

/// `Number.MAX_SAFE_INTEGER`: TypeScript peers cannot represent a larger value exactly.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Secrets and verification digits that must never travel inside a QR code.
const FORBIDDEN_KEYS: &[&str] = &[
    "token",
    "jwt",
    "assertion",
    "secret",
    "psk",
    "roomkey",
    "verifycode",
    "code",
    "numbermatch",
    "oauthtoken",
    "privatekey",
    "signseed",
    "seed",
    "password",
    "passcode",
    "otp",
    "pin",
];

/// Which approval a QR code asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApprovalQrTarget {
    MeshJoin,
    TempWeb,
}

/// `goat2-approve:mesh/v1?c=…&p=…&m=…&a=…&r=…&e=…`: a new computer asks to join a mesh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshJoinQrPayload {
    pub join_challenge: String,
    pub new_device_pub_key_hash: String,
    pub target_mesh_id: String,
    pub approver_node_id: String,
    pub request_id: String,
    pub exp_sec: u64,
    pub raw: String,
}

/// `goat2-approve:web/v1?s=…&n=…&p=…&o=…&e=…`: a browser asks for a temporary session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TempWebQrPayload {
    pub qr_session_id: String,
    pub nonce: String,
    pub web_pub_key_hash: String,
    pub origin: String,
    pub exp_sec: u64,
    pub raw: String,
}

/// What one scanned string is to the approval scanner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalQrScan {
    MeshJoin(MeshJoinQrPayload),
    TempWeb(TempWebQrPayload),
    Expired {
        target: ApprovalQrTarget,
        exp_sec: u64,
        reason: String,
    },
    Invalid {
        reason: String,
    },
    /// Not an approval code at all: the caller may try it as a pairing code.
    NotApprovalQr,
}

/// Classifies a string scanned by the in-app camera.
pub fn classify_approval_qr(raw: &str, now_ms: u64) -> ApprovalQrScan {
    let trimmed = raw.trim_matches(is_js_whitespace);
    let Some(rest) = strip_scheme(trimmed) else {
        return if is_external_approval_link(trimmed) {
            invalid("External deep-link approval URLs are not allowed; scan the in-app QR code")
        } else {
            ApprovalQrScan::NotApprovalQr
        };
    };
    if trimmed.len() > MAX_DEEP_LINK_URL_BYTES {
        return invalid("QR payload exceeds the maximum allowed size");
    }
    if rest.starts_with("//") {
        return invalid("QR URI must use opaque path without // authority");
    }
    let now_sec = now_ms / 1000;
    let path = rest.split('?').next().unwrap_or_default();
    let parsed = match path {
        MESH_PATH => parse_mesh_join(trimmed, rest, now_sec).map(ApprovalQrScan::MeshJoin),
        WEB_PATH => parse_temp_web(trimmed, rest, now_sec).map(ApprovalQrScan::TempWeb),
        _ => Err(Refusal::Invalid(format!(
            "Unsupported approval QR target \"{path}\""
        ))),
    };
    parsed.unwrap_or_else(Into::into)
}

fn invalid(reason: &str) -> ApprovalQrScan {
    ApprovalQrScan::Invalid {
        reason: reason.into(),
    }
}

/// Why an approval code was not accepted.
enum Refusal {
    Expired {
        target: ApprovalQrTarget,
        exp_sec: u64,
        reason: String,
    },
    Invalid(String),
}

impl From<Refusal> for ApprovalQrScan {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Expired {
                target,
                exp_sec,
                reason,
            } => Self::Expired {
                target,
                exp_sec,
                reason,
            },
            Refusal::Invalid(reason) => Self::Invalid { reason },
        }
    }
}

fn parse_mesh_join(raw: &str, rest: &str, now_sec: u64) -> Result<MeshJoinQrPayload, Refusal> {
    let params = Params::parse(raw, rest, MESH_KEYS).map_err(Refusal::Invalid)?;
    Ok(MeshJoinQrPayload {
        join_challenge: params.take("c", "joinChallenge", |v| is_base64url(v, 22, 22))?,
        new_device_pub_key_hash: params
            .take("p", "newDevicePubKeyHash", |v| is_base64url(v, 43, 43))?,
        target_mesh_id: params.take("m", "targetMeshId", is_safe_id)?,
        approver_node_id: params.take("a", "approverNodeId", is_safe_id)?,
        request_id: params.take("r", "requestId", |v| is_base64url(v, 12, 64))?,
        exp_sec: params.expiry(
            now_sec,
            ApprovalQrTarget::MeshJoin,
            "Mesh-join",
            MESH_JOIN_QR_MAX_PARSE_TTL_SEC,
        )?,
        raw: raw.to_owned(),
    })
}

fn parse_temp_web(raw: &str, rest: &str, now_sec: u64) -> Result<TempWebQrPayload, Refusal> {
    let params = Params::parse(raw, rest, WEB_KEYS).map_err(Refusal::Invalid)?;
    let qr_session_id = params.take("s", "qrSessionId", |v| is_base64url(v, 12, 64))?;
    let nonce = params.take("n", "nonce", |v| is_base64url(v, 22, 22))?;
    let web_pub_key_hash = params.take("p", "webPubKeyHash", |v| is_base64url(v, 43, 43))?;
    let origin = params.get("o");
    check_temp_web_origin(origin, false).map_err(Refusal::Invalid)?;
    Ok(TempWebQrPayload {
        qr_session_id,
        nonce,
        web_pub_key_hash,
        origin: origin.to_owned(),
        exp_sec: params.expiry(
            now_sec,
            ApprovalQrTarget::TempWeb,
            "Temporary web",
            TEMP_WEB_QR_MAX_PARSE_TTL_SEC,
        )?,
        raw: raw.to_owned(),
    })
}

/// The decoded query of an approval URI, holding exactly the keys its path allows.
struct Params(Vec<(String, String)>);

impl Params {
    fn parse(raw: &str, rest: &str, keys: &[&str]) -> Result<Self, String> {
        if raw
            .chars()
            .any(|c| is_js_whitespace(c) || c <= '\u{1F}' || c == '\u{7F}')
        {
            return Err("QR URI must not contain whitespace or control characters".into());
        }
        if raw.contains('#') {
            return Err("QR URI must not contain a fragment".into());
        }
        let Some((_, query)) = rest.split_once('?') else {
            return Err("QR URI is missing query parameters".into());
        };
        if query.is_empty() {
            return Err("QR URI query string is empty".into());
        }

        let mut params: Vec<(String, String)> = Vec::with_capacity(keys.len());
        for segment in query.split('&') {
            if segment.is_empty() {
                return Err("QR URI contains an empty query segment".into());
            }
            let Some((raw_key, raw_value)) = segment.split_once('=').filter(|(k, _)| !k.is_empty())
            else {
                return Err("QR URI contains a malformed query parameter".into());
            };
            if segment.contains('+') {
                return Err("QR URI must not contain unencoded '+' characters".into());
            }
            let (Some(key), Some(value)) = (percent_decode(raw_key), percent_decode(raw_value))
            else {
                return Err("QR URI contains invalid percent-encoding".into());
            };
            let normalized = key.to_lowercase().replace(['_', '-'], "");
            if FORBIDDEN_KEYS.contains(&normalized.as_str()) {
                return Err(format!(
                    "Forbidden secret or verification parameter \"{key}\" is not allowed in QR"
                ));
            }
            if params.iter().any(|(seen, _)| *seen == key) {
                return Err(format!("Duplicate query parameter \"{key}\""));
            }
            params.push((key, value));
        }

        if let Some((key, _)) = params.iter().find(|(k, _)| !keys.contains(&k.as_str())) {
            return Err(format!("Unexpected query parameter \"{key}\""));
        }
        if let Some(key) = keys.iter().find(|k| params.iter().all(|(p, _)| p != *k)) {
            return Err(format!("Missing required query parameter \"{key}\""));
        }
        Ok(Self(params))
    }

    /// The value of a key [`Self::parse`] already required.
    fn get(&self, key: &str) -> &str {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map_or("", |(_, value)| value)
    }

    fn take(
        &self,
        key: &str,
        name: &str,
        is_valid: impl Fn(&str) -> bool,
    ) -> Result<String, Refusal> {
        let value = self.get(key);
        if is_valid(value) {
            Ok(value.to_owned())
        } else {
            Err(Refusal::Invalid(format!("Invalid {name} ({key}) format")))
        }
    }

    fn expiry(
        &self,
        now_sec: u64,
        target: ApprovalQrTarget,
        label: &str,
        max_ttl_sec: u64,
    ) -> Result<u64, Refusal> {
        let Some(exp_sec) = parse_expiry(self.get("e")) else {
            return Err(Refusal::Invalid("Invalid expiry (e) timestamp".into()));
        };
        if now_sec >= exp_sec {
            return Err(Refusal::Expired {
                target,
                exp_sec,
                reason: format!("{label} QR code has expired"),
            });
        }
        if exp_sec - now_sec > max_ttl_sec {
            return Err(Refusal::Invalid(format!(
                "{label} QR expiry exceeds maximum {max_ttl_sec}s window"
            )));
        }
        Ok(exp_sec)
    }
}

fn parse_expiry(raw: &str) -> Option<u64> {
    if raw.starts_with('0') || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok().filter(|v| *v <= MAX_SAFE_INTEGER)
}

/// Whether a temporary login may name this web origin, or why not. `allow_loopback` also takes a local test server and is
/// never set by a release.
pub fn check_temp_web_origin(origin: &str, allow_loopback: bool) -> Result<(), String> {
    if origin.is_empty() {
        return Err("Origin must be a non-empty string".into());
    }
    if origin
        .chars()
        .any(|c| is_js_whitespace(c) || c <= '\u{1F}' || c == '\u{7F}')
    {
        return Err("Origin must not contain whitespace or control characters".into());
    }
    if origin.contains(['@', '?', '#', '\\']) {
        return Err("Origin must not contain userinfo, query, fragment, or backslash".into());
    }
    if TEMP_WEB_ALLOWED_ORIGINS.contains(&origin) {
        return Ok(());
    }
    match loopback_port(origin).filter(|_| allow_loopback) {
        Some(None | Some(1..=65535)) => Ok(()),
        Some(_) => Err("Loopback origin port must be within 1..=65535".into()),
        None => Err(format!(
            "Origin \"{origin}\" is not in the allowed HTTPS origin allowlist"
        )),
    }
}

/// The port of an `http(s)` origin on this machine (`None` without one), or `None` for any other origin.
fn loopback_port(origin: &str) -> Option<Option<u32>> {
    let rest = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))?;
    let after = ["localhost", "127.0.0.1", "[::1]"]
        .iter()
        .find_map(|host| rest.strip_prefix(host))?;
    if after.is_empty() {
        return Some(None);
    }
    let port = after.strip_prefix(':')?;
    let is_port = (1..=5).contains(&port.len())
        && !port.starts_with('0')
        && port.bytes().all(|b| b.is_ascii_digit());
    port.parse().ok().filter(|_| is_port).map(Some)
}

/// Whether a link from outside the app asks for an approval. Those are refused everywhere: only the in-app scanner reads
/// approval codes.
pub fn is_blocked_approval_link(raw: &str) -> bool {
    let trimmed = raw.trim_matches(is_js_whitespace);
    strip_scheme(trimmed).is_some() || is_external_approval_link(trimmed)
}

fn strip_scheme(raw: &str) -> Option<&str> {
    let (scheme, rest) = raw.split_at_checked(SCHEME.len())?;
    scheme.eq_ignore_ascii_case(SCHEME).then_some(rest)
}

/// `goat2*://approve…`, `mesh-join…` or `web-login…`, also behind an Expo `<host>/--/` prefix.
fn is_external_approval_link(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    let Some((scheme, after)) = lower.split_once("://") else {
        return false;
    };
    let is_goat_scheme = scheme.strip_prefix("goat2").is_some_and(|suffix| {
        suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'))
    });
    if !is_goat_scheme {
        return false;
    }
    let is_approval = |route: &str| {
        ["approve", "mesh-join", "web-login"]
            .iter()
            .any(|blocked| route.starts_with(blocked))
    };
    let route = after.trim_start_matches('/');
    let behind_expo_host = || {
        let host_len = route.find(['/', '?', '#']).unwrap_or(route.len());
        route[host_len..].strip_prefix("/--/")
    };
    is_approval(route)
        || behind_expo_host().is_some_and(is_approval)
        || route.strip_prefix("--/").is_some_and(is_approval)
}

fn is_base64url(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_safe_id(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// JavaScript `\s`, the set every other parser of these codes trims and rejects.
fn is_js_whitespace(c: char) -> bool {
    c == '\u{FEFF}' || (c.is_whitespace() && c != '\u{85}')
}

/// `decodeURIComponent`: `None` on a broken escape or on bytes that are not UTF-8.
fn percent_decode(raw: &str) -> Option<String> {
    let mut bytes = raw.bytes();
    let mut out = Vec::with_capacity(raw.len());
    while let Some(byte) = bytes.next() {
        out.push(if byte == b'%' {
            decode_hex_pair(bytes.next()?, bytes.next()?)?
        } else {
            byte
        });
    }
    String::from_utf8(out).ok()
}

/// Why a transcript could not be built. Names the field, never its value.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ApprovalTranscriptError {
    #[error("{field} must be exactly 32 bytes, got {actual}")]
    KeyLength { field: &'static str, actual: usize },
    #[error("{field} exceeds the largest integer every client can sign")]
    IntegerOutOfRange { field: &'static str },
    #[error("{field} is too long for a transcript field")]
    FieldTooLong { field: &'static str },
}

/// Inputs of [`mesh_join_approve_v1_transcript`]. No `Debug`: it holds the verification code.
pub struct MeshJoinApproveV1<'a> {
    pub mesh_id: &'a str,
    pub account_id: &'a str,
    pub approver_node_id: &'a str,
    pub request_id: &'a str,
    pub join_challenge: &'a str,
    pub qr_expires_at_ms: u64,
    pub new_device_sign_pub: &'a [u8],
    pub new_device_noise_pub: &'a [u8],
    pub host_fingerprint: &'a str,
    pub verify_code: &'a str,
    pub approver_phone_id: &'a str,
    pub approver_sign_pub: &'a [u8],
    pub approved_at_ms: u64,
}

/// Inputs of [`temp_web_grant_v1_transcript`]. The scope is always [`TEMP_WEB_SESSION_SCOPE`].
pub struct TempWebGrantV1<'a> {
    pub account_id: &'a str,
    pub mesh_id: &'a str,
    pub target_node_id: &'a str,
    pub grant_id: &'a str,
    pub session_id: &'a str,
    pub nonce: &'a str,
    pub origin: &'a str,
    pub web_sign_pub: &'a [u8],
    pub web_noise_pub: &'a [u8],
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub idle_timeout_ms: u64,
    pub approver_phone_id: &'a str,
    pub approver_sign_pub: &'a [u8],
}

/// `"goat2-qr-mesh-join/v1\0"` and the approval's fields: what the phone signs to let a computer into its mesh.
pub fn mesh_join_approve_v1_transcript(
    p: &MeshJoinApproveV1<'_>,
) -> Result<Vec<u8>, ApprovalTranscriptError> {
    let mut out = Transcript::new(b"goat2-qr-mesh-join/v1\0");
    out.text("mesh_id", p.mesh_id)?;
    out.text("account_id", p.account_id)?;
    out.text("approver_node_id", p.approver_node_id)?;
    out.text("request_id", p.request_id)?;
    out.text("join_challenge", p.join_challenge)?;
    out.integer("qr_expires_at_ms", p.qr_expires_at_ms)?;
    out.key("new_device_sign_pub", p.new_device_sign_pub)?;
    out.key("new_device_noise_pub", p.new_device_noise_pub)?;
    out.text("host_fingerprint", p.host_fingerprint)?;
    out.text("verify_code", p.verify_code)?;
    out.text("approver_phone_id", p.approver_phone_id)?;
    out.key("approver_sign_pub", p.approver_sign_pub)?;
    out.integer("approved_at_ms", p.approved_at_ms)?;
    Ok(out.0)
}

/// `"goat2-temp-web-grant/v1\0"` and the grant's fields: what the phone signs to give a browser a session.
pub fn temp_web_grant_v1_transcript(
    p: &TempWebGrantV1<'_>,
) -> Result<Vec<u8>, ApprovalTranscriptError> {
    let mut out = Transcript::new(b"goat2-temp-web-grant/v1\0");
    out.text("account_id", p.account_id)?;
    out.text("mesh_id", p.mesh_id)?;
    out.text("target_node_id", p.target_node_id)?;
    out.text("grant_id", p.grant_id)?;
    out.text("session_id", p.session_id)?;
    out.text("nonce", p.nonce)?;
    out.text("origin", p.origin)?;
    out.key("web_sign_pub", p.web_sign_pub)?;
    out.key("web_noise_pub", p.web_noise_pub)?;
    out.text("scope", TEMP_WEB_SESSION_SCOPE)?;
    out.integer("issued_at_ms", p.issued_at_ms)?;
    out.integer("expires_at_ms", p.expires_at_ms)?;
    out.integer("idle_timeout_ms", p.idle_timeout_ms)?;
    out.text("approver_phone_id", p.approver_phone_id)?;
    out.key("approver_sign_pub", p.approver_sign_pub)?;
    Ok(out.0)
}

/// `"goat2-phone-bind-pair/v1\0"`: binds the phone's approval key to one pairing handshake.
pub fn phone_bind_pair_v1_transcript(
    noise_pub: &[u8],
    handshake_hash: &[u8],
    sign_pub: &[u8],
) -> Result<Vec<u8>, ApprovalTranscriptError> {
    let mut out = Transcript::new(b"goat2-phone-bind-pair/v1\0");
    out.key("noise_pub", noise_pub)?;
    out.key("handshake_hash", handshake_hash)?;
    out.key("sign_pub", sign_pub)?;
    Ok(out.0)
}

/// `"goat2-phone-bind-session/v1\0"`: binds the approval key of a phone that is already paired.
pub fn phone_bind_session_v1_transcript(
    mesh_id: &str,
    phone_id: &str,
    pairing_gen: u64,
    noise_pub: &[u8],
    sign_pub: &[u8],
) -> Result<Vec<u8>, ApprovalTranscriptError> {
    let mut out = Transcript::new(b"goat2-phone-bind-session/v1\0");
    out.text("mesh_id", mesh_id)?;
    out.text("phone_id", phone_id)?;
    out.integer("pairing_gen", pairing_gen)?;
    out.key("noise_pub", noise_pub)?;
    out.key("sign_pub", sign_pub)?;
    Ok(out.0)
}

/// Domain tag, then each field: text behind a big-endian `u32` byte length, integers as big-endian `u64`, keys as is.
struct Transcript(Vec<u8>);

impl Transcript {
    fn new(tag: &[u8]) -> Self {
        let mut out = Vec::with_capacity(384);
        out.extend_from_slice(tag);
        Self(out)
    }

    fn text(&mut self, field: &'static str, value: &str) -> Result<(), ApprovalTranscriptError> {
        let len = u32::try_from(value.len())
            .map_err(|_| ApprovalTranscriptError::FieldTooLong { field })?;
        self.0.extend_from_slice(&len.to_be_bytes());
        self.0.extend_from_slice(value.as_bytes());
        Ok(())
    }

    fn integer(&mut self, field: &'static str, value: u64) -> Result<(), ApprovalTranscriptError> {
        if value > MAX_SAFE_INTEGER {
            return Err(ApprovalTranscriptError::IntegerOutOfRange { field });
        }
        self.0.extend_from_slice(&value.to_be_bytes());
        Ok(())
    }

    fn key(&mut self, field: &'static str, value: &[u8]) -> Result<(), ApprovalTranscriptError> {
        if value.len() != 32 {
            return Err(ApprovalTranscriptError::KeyLength {
                field,
                actual: value.len(),
            });
        }
        self.0.extend_from_slice(value);
        Ok(())
    }
}
