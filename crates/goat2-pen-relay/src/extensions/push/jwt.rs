//! Push JWTs and HTTPS (`pen/internal/relayserver/push_jwt.go`, `push.go:83-90`). [`PushHttpClient`] refuses
//! redirects, parses 8 KiB and drains up to 64 KiB more. Dropping the future cancels a send.

use std::fmt;
use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::provider::{
    PUSH_KIND_DISMISS, PUSH_MAX_ALERT_TEXT, PUSH_MAX_BADGE, PUSH_MAX_COLLAPSE_ID,
    PUSH_MAX_EVENT_ID, PushMessage, PushOutcome, PushProviderError, valid_push_kind,
};

pub(crate) mod client;
pub(crate) mod der;
#[cfg(test)]
pub(crate) mod test_gateway;
#[cfg(test)]
pub(crate) mod test_keys;
#[cfg(test)]
mod tests;

pub use client::{PushHttpClient, PushHttpTimeouts};

/// How much of a gateway answer is parsed (`pushRespLimit`).
pub const PUSH_RESP_LIMIT: usize = 8 << 10;
/// How much more is read so the connection can be reused (`pushDrainLimit`).
pub const PUSH_DRAIN_LIMIT: usize = 64 << 10;

/// `pushCollapseDismissPrefix` (`push.go:80`): keys an Android dismiss per thread so only the newest is kept.
pub const PUSH_COLLAPSE_DISMISS_PREFIX: &str = "goat-dismiss:";

/// Provider setup errors may name a field or path, never a value or file contents.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct PushConfigError(pub String);

impl PushConfigError {
    pub(crate) fn new(text: impl Into<String>) -> Self {
        PushConfigError(text.into())
    }
}

/// Only delivery omits error text. Errors must exclude tokens, key material and payloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// `PushDelivered, nil`.
    Delivered,
    /// `PushTokenGone, err`: the relay prunes the registration.
    TokenGone(PushProviderError),
    /// `PushFailed, err`: the registration stays.
    Failed(PushProviderError),
}

impl Delivery {
    pub(crate) fn gone(text: impl Into<String>) -> Self {
        Delivery::TokenGone(PushProviderError(text.into()))
    }

    pub(crate) fn failed(text: impl Into<String>) -> Self {
        Delivery::Failed(PushProviderError(text.into()))
    }

    /// The outcome alone.
    pub fn outcome(&self) -> PushOutcome {
        match self {
            Delivery::Delivered => PushOutcome::Delivered,
            Delivery::TokenGone(_) => PushOutcome::TokenGone,
            Delivery::Failed(_) => PushOutcome::Failed,
        }
    }

    /// The error, for every outcome but delivery.
    pub fn error(&self) -> Option<&PushProviderError> {
        match self {
            Delivery::Delivered => None,
            Delivery::TokenGone(e) | Delivery::Failed(e) => Some(e),
        }
    }

    /// [`super::PushProvider::send`] drops token-gone text and preserves failures (`push.go:979`).
    pub fn into_result(self) -> Result<PushOutcome, PushProviderError> {
        match self {
            Delivery::Delivered => Ok(PushOutcome::Delivered),
            Delivery::TokenGone(_) => Ok(PushOutcome::TokenGone),
            Delivery::Failed(e) => Err(e),
        }
    }
}

/// Match Go's escapes for HTML characters and U+2028/U+2029 so JWT bytes and the APNs 4096-byte check agree.
struct GoJsonFormatter;

impl serde_json::ser::Formatter for GoJsonFormatter {
    fn write_string_fragment<W>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()>
    where
        W: ?Sized + Write,
    {
        let mut start = 0;
        for (i, c) in fragment.char_indices() {
            let escape = match c {
                '<' => "\\u003c",
                '>' => "\\u003e",
                '&' => "\\u0026",
                '\u{2028}' => "\\u2028",
                '\u{2029}' => "\\u2029",
                _ => continue,
            };
            writer.write_all(&fragment.as_bytes()[start..i])?;
            writer.write_all(escape.as_bytes())?;
            start = i + c.len_utf8();
        }
        writer.write_all(&fragment.as_bytes()[start..])
    }
}

/// `json.Marshal`: the struct's fields in order, maps sorted by key (use `BTreeMap`), Go's escapes.
pub(crate) fn go_json<T: Serialize>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut out = Vec::with_capacity(256);
    let mut ser = serde_json::Serializer::with_formatter(&mut out, GoJsonFormatter);
    value.serialize(&mut ser)?;
    Ok(out)
}

/// `pushB64`: unpadded base64url.
pub(crate) fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// `pushJWTSegment`: `value` JSON-encoded as one base64url JWT segment.
pub(crate) fn jwt_segment<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    Ok(b64url(&go_json(value)?))
}

/// Limit gateway codes to 1–48 ASCII letters or underscores to exclude echoed tokens. Otherwise use "unknown".
pub(crate) fn safe_code(s: &str) -> &str {
    if s.is_empty() || s.len() > 48 || !s.bytes().all(|c| c.is_ascii_alphabetic() || c == b'_') {
        return "unknown";
    }
    s
}

/// Use the configured HTTPS base or `def`, trimming trailing slashes. Require a host and no userinfo, query or
/// fragment. Unlike Go, reject opaque URLs and empty queries that hyper cannot send.
pub(crate) fn base_url(name: &str, raw: &str, def: &str) -> Result<String, PushConfigError> {
    let raw = if raw.is_empty() { def } else { raw };
    let refuse = || {
        PushConfigError(format!(
            "{name} must be an https URL without credentials, query or fragment"
        ))
    };
    let parsed = url::Url::parse(raw).map_err(|_| refuse())?;
    let has_authority = raw
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"));
    if parsed.scheme() != "https"
        || !has_authority
        || parsed.host_str().is_none_or(str::is_empty)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(refuse());
    }
    let trimmed = raw.trim_end_matches('/');
    // Every request URL is this base plus a path; it must parse for hyper with the same authority.
    let probe: hyper::Uri = format!("{trimmed}/x").parse().map_err(|_| refuse())?;
    if probe.authority().is_none() || probe.query().is_some() {
        return Err(refuse());
    }
    Ok(trimmed.to_string())
}

/// Read at most `max` credential bytes. Errors name the path only.
pub(crate) fn read_bounded_file(
    path: &Path,
    max: usize,
) -> Result<Zeroizing<Vec<u8>>, PushConfigError> {
    use std::io::Read as _;
    let shown = path.display();
    let file = std::fs::File::open(path)
        .map_err(|e| PushConfigError(format!("open {shown}: {}", go_io_text(&e))))?;
    let mut out = Zeroizing::new(Vec::new());
    let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
    file.take(limit)
        .read_to_end(&mut out)
        .map_err(|e| PushConfigError(format!("read {shown}: {}", go_io_text(&e))))?;
    if out.len() > max {
        return Err(PushConfigError(format!(
            "{shown} is larger than {max} bytes"
        )));
    }
    if out.is_empty() {
        return Err(PushConfigError(format!("{shown} is empty")));
    }
    Ok(out)
}

/// Match Go's errno text by lowercasing the initial letter and omitting Rust's OS code suffix.
pub(crate) fn go_io_text(e: &io::Error) -> String {
    let text = e.to_string();
    let text = match (e.raw_os_error(), text.rfind(" (os error ")) {
        (Some(_), Some(i)) => &text[..i],
        _ => text.as_str(),
    };
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `pushValidateMessage`: the fields both adapters rely on. Errors name the field, never its value.
pub(crate) fn validate_message(m: &PushMessage) -> Result<(), &'static str> {
    if m.sealed.as_ref().is_some_and(|e| !e.is_valid()) {
        return Err("bad sealed envelope");
    }
    if m.sealed.is_none() && !valid_push_kind(&m.kind) {
        return Err("unknown push kind");
    }
    if m.kind == PUSH_KIND_DISMISS && m.thread_id.is_empty() {
        return Err("dismiss needs a thread id");
    }
    if m.event_id.len() > PUSH_MAX_EVENT_ID {
        return Err("event id too long");
    }
    if m.title.len() > PUSH_MAX_ALERT_TEXT || m.body.len() > PUSH_MAX_ALERT_TEXT {
        return Err("alert text too long");
    }
    if m.ttl.is_zero() {
        return Err("ttl must be positive");
    }
    if m.badge.is_some_and(|b| !(0..=PUSH_MAX_BADGE).contains(&b)) {
        return Err("badge out of range");
    }
    if m.collapse_id.len() > PUSH_MAX_COLLAPSE_ID {
        return Err("collapse id longer than 64 bytes");
    }
    Ok(())
}

/// `pushTTLSeconds`: a positive TTL rounded up to whole seconds, at least 1.
pub(crate) fn ttl_seconds(d: Duration) -> u64 {
    let s = d.as_secs();
    let s = if d.subsec_nanos() != 0 {
        s.saturating_add(1)
    } else {
        s
    };
    s.max(1)
}

/// Hash long thread IDs to keep dismiss collapse keys within 64 bytes (`push.go:83-90`).
pub fn dismiss_collapse_id(thread_id: &str) -> String {
    if PUSH_COLLAPSE_DISMISS_PREFIX.len() + thread_id.len() <= PUSH_MAX_COLLAPSE_ID {
        return format!("{PUSH_COLLAPSE_DISMISS_PREFIX}{thread_id}");
    }
    let sum = Sha256::digest(thread_id.as_bytes());
    format!("{PUSH_COLLAPSE_DISMISS_PREFIX}{}", hex::encode(&sum[..16]))
}

/// `t.Unix()` of a wall-clock time: whole seconds since the epoch, rounded down (negative before 1970).
pub(crate) fn unix_seconds(t: SystemTime) -> i64 {
    unix_seconds_after(t, Duration::ZERO)
}

/// `t.Add(d).Unix()`, computed without overflow or panics for any `d`.
pub(crate) fn unix_seconds_after(t: SystemTime, d: Duration) -> i64 {
    let base: i128 = match t.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).unwrap_or(i128::MAX),
        Err(before) => -i128::try_from(before.duration().as_nanos()).unwrap_or(i128::MAX),
    };
    let total = base.saturating_add(i128::try_from(d.as_nanos()).unwrap_or(i128::MAX));
    let secs = total.div_euclid(1_000_000_000);
    i64::try_from(secs).unwrap_or(if secs < 0 { i64::MIN } else { i64::MAX })
}

/// Exclude URLs (APNs paths contain tokens) and redact any remaining secrets from transport errors.
pub(crate) fn request_error(
    prefix: &str,
    err: &impl fmt::Display,
    secrets: &[&str],
) -> PushProviderError {
    let mut text = err.to_string();
    for s in secrets {
        if !s.is_empty() {
            text = text.replace(s, "[redacted]");
        }
    }
    PushProviderError(format!("{prefix}: request failed: {text}"))
}

/// Return the first recognized PEM label and DER. Unlike Go's `pem.Decode`, rustls skips unknown labels.
pub(crate) fn first_pem_block(
    input: &[u8],
) -> Option<(rustls_pki_types::pem::SectionKind, Zeroizing<Vec<u8>>)> {
    let mut reader = input;
    match rustls_pki_types::pem::from_buf(&mut reader) {
        Ok(Some((kind, der))) => Some((kind, Zeroizing::new(der))),
        _ => None,
    }
}

/// Prefer exact keys, then the first ASCII case-insensitive match.
pub(crate) fn go_field<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Option<&'a serde_json::Value> {
    object.get(name).or_else(|| {
        object
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    })
}

/// Missing and null strings decode as empty. Other nonstrings fail the entire decode.
pub(crate) fn go_string_field(
    object: &serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Result<String, ()> {
    match go_field(object, name) {
        None | Some(serde_json::Value::Null) => Ok(String::new()),
        Some(serde_json::Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(()),
    }
}

/// Accept only JSON objects or null, which leaves an empty struct.
pub(crate) fn go_object(raw: &[u8]) -> Result<serde_json::Map<String, serde_json::Value>, ()> {
    match serde_json::from_slice::<serde_json::Value>(raw) {
        Ok(serde_json::Value::Object(map)) => Ok(map),
        Ok(serde_json::Value::Null) => Ok(serde_json::Map::new()),
        _ => Err(()),
    }
}
