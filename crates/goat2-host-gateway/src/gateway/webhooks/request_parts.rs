//! Reading the parts of a delivery that take part in verification: headers, timestamps, signatures and delivery ids.

use super::*;

pub(super) const HMAC_SHA256_TAG_LEN: usize = 32;

pub(super) enum HeaderLookup<'a> {
    Missing,
    Single(&'a str),
    Duplicate,
}

pub(super) fn lookup_header_ci<'a>(
    headers: &'a BTreeMap<String, String>,
    name: &str,
) -> HeaderLookup<'a> {
    let mut found: Option<&'a str> = None;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case(name) {
            if found.is_some() {
                return HeaderLookup::Duplicate;
            }
            found = Some(v.as_str());
        }
    }
    match found {
        Some(v) => HeaderLookup::Single(v),
        None => HeaderLookup::Missing,
    }
}

pub(super) fn lookup_aliased_header<'a>(
    headers: &'a BTreeMap<String, String>,
    primary: &str,
    alias: &str,
) -> HeaderLookup<'a> {
    let primary = lookup_header_ci(headers, primary);
    let alias = lookup_header_ci(headers, alias);
    match (primary, alias) {
        (HeaderLookup::Duplicate, _) | (_, HeaderLookup::Duplicate) => HeaderLookup::Duplicate,
        (HeaderLookup::Missing, value) | (value, HeaderLookup::Missing) => value,
        (HeaderLookup::Single(a), HeaderLookup::Single(b)) if a == b => HeaderLookup::Single(a),
        (HeaderLookup::Single(_), HeaderLookup::Single(_)) => HeaderLookup::Duplicate,
    }
}

pub(super) fn is_json(headers: &BTreeMap<String, String>) -> bool {
    let HeaderLookup::Single(content_type) = lookup_header_ci(headers, "content-type") else {
        return false;
    };
    let media_type = content_type.split(';').next().unwrap_or_default();
    media_type.trim().eq_ignore_ascii_case("application/json")
}

/// Accept a timestamp of strict Unix seconds inside the replay window and at most [MAX_FUTURE_SKEW_SECS] ahead.
pub(super) fn validate_timestamp_window(
    raw: &str,
    now_ms: u64,
    replay_window_secs: u32,
) -> Result<(), &'static str> {
    let Some(ts_secs) = parse_strict_unix_seconds(raw) else {
        return Err("webhook timestamp header is malformed");
    };
    let now_secs = (now_ms / 1000) as i64;
    if ts_secs < now_secs.saturating_sub(i64::from(replay_window_secs))
        || ts_secs > now_secs.saturating_add(MAX_FUTURE_SKEW_SECS)
    {
        return Err("webhook timestamp is outside the accepted replay window");
    }
    Ok(())
}

fn parse_strict_unix_seconds(raw: &str) -> Option<i64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<i64>().ok()
}

pub(super) fn decode_signature_32(
    encoded: &str,
    encoding: WebhookSignatureEncoding,
) -> Option<[u8; HMAC_SHA256_TAG_LEN]> {
    match encoding {
        WebhookSignatureEncoding::Hex => decode_hex_32(encoded),
        WebhookSignatureEncoding::Base64 => {
            let decoded = BASE64_STANDARD.decode(encoded).ok()?;
            decoded.try_into().ok()
        }
    }
}

pub(super) fn decode_hex_32(raw: &str) -> Option<[u8; HMAC_SHA256_TAG_LEN]> {
    let bytes = raw.as_bytes();
    if bytes.len() != HMAC_SHA256_TAG_LEN * 2 {
        return None;
    }
    let mut out = [0u8; HMAC_SHA256_TAG_LEN];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(super) enum DeliveryIdParse {
    Valid(Option<String>),
    Invalid,
}

pub(super) fn parse_delivery_id(raw: Option<&str>) -> DeliveryIdParse {
    let Some(value) = raw else {
        return DeliveryIdParse::Valid(None);
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return DeliveryIdParse::Valid(None);
    }
    if trimmed.len() > MAX_DELIVERY_ID_LEN || !trimmed.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return DeliveryIdParse::Invalid;
    }
    DeliveryIdParse::Valid(Some(trimmed.to_owned()))
}

/// The delivery id: the caller's, or the header this endpoint's sender puts it in.
pub(super) fn resolve_delivery_id(
    req: &InboundWebhookRequest,
    endpoint: &WebhookEndpoint,
) -> DeliveryIdParse {
    if req.delivery_id.is_some() {
        return parse_delivery_id(req.delivery_id.as_deref());
    }
    let names: &[&str] = match (endpoint.sender, endpoint.scheme) {
        (Some(WebhookSender::Linear), _) => &["Linear-Delivery"],
        // Taken from the signed body once it is verified.
        (Some(WebhookSender::Stripe), _) => &[],
        (None, WebhookAuthScheme::GitHub) => &["X-GitHub-Delivery"],
        (None, WebhookAuthScheme::StandardWebhooks) => {
            return match lookup_aliased_header(&req.headers, "webhook-id", "svix-id") {
                HeaderLookup::Single(value) => parse_delivery_id(Some(value)),
                HeaderLookup::Missing | HeaderLookup::Duplicate => DeliveryIdParse::Valid(None),
            };
        }
        _ => &["Idempotency-Key", "X-Webhook-Id"],
    };
    for name in names {
        match lookup_header_ci(&req.headers, name) {
            HeaderLookup::Missing => {}
            HeaderLookup::Duplicate => return DeliveryIdParse::Invalid,
            HeaderLookup::Single(value) => return parse_delivery_id(Some(value)),
        }
    }
    DeliveryIdParse::Valid(None)
}
