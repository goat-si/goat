//! Webhook signature computation and credential scrubbing for headers and query strings.

use super::*;

/// Pure helper to compute an HMAC-SHA256 webhook signature header value for the `Standard` scheme.
///
/// When `timestamp` is `Some(ts)`, signs `"{ts}.{body}"`; when `None`, signs `{body}` directly.
pub fn compute_webhook_signature(
    secret: &WebhookSecret,
    timestamp: Option<&str>,
    body: &[u8],
    encoding: WebhookSignatureEncoding,
    prefix: Option<&str>,
) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
    if let Some(ts) = timestamp {
        mac.update(ts.as_bytes());
        mac.update(b".");
    }
    mac.update(body);
    let tag = mac.finalize().into_bytes();
    let encoded = match encoding {
        WebhookSignatureEncoding::Hex => encode_hex_lower(&tag),
        WebhookSignatureEncoding::Base64 => BASE64_STANDARD.encode(tag),
    };
    match prefix {
        Some(p) => format!("{p}{encoded}"),
        None => encoded,
    }
}

/// Pure helper to compute a GitHub `X-Hub-Signature-256` header value (`sha256=<hex>` over raw body).
pub fn compute_github_signature(secret: &WebhookSecret, body: &[u8]) -> String {
    compute_webhook_signature(
        secret,
        None,
        body,
        WebhookSignatureEncoding::Hex,
        Some("sha256="),
    )
}

/// Pure helper to compute a Slack `X-Slack-Signature` header value (`v0=<hex>` over `"v0:{ts}:{body}"`).
pub fn compute_slack_signature(secret: &WebhookSecret, timestamp: &str, body: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
    mac.update(b"v0:");
    mac.update(timestamp.as_bytes());
    mac.update(b":");
    mac.update(body);
    let tag = mac.finalize().into_bytes();
    format!("v0={}", encode_hex_lower(&tag))
}

/// Placeholder written for redacted webhook credential headers and query parameters.
pub const REDACTED_WEBHOOK_CREDENTIAL: &str = "[redacted]";

/// Return whether a webhook header or query parameter name may carry a credential or signature.
pub fn is_webhook_credential_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "authorization",
        "cookie",
        "token",
        "secret",
        "signature",
        "key",
        "password",
        "auth",
        "credential",
        "hmac",
        "jwt",
        "assertion",
        "x-goat-relay-",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Normalize webhook headers for durable storage or template rendering, stripping internal
/// `x-goat-internal-*` headers and redacting any credential or configured signature header values.
pub fn scrub_webhook_headers(
    headers: &BTreeMap<String, String>,
    signature_header: Option<&str>,
) -> BTreeMap<String, String> {
    let mut scrubbed = BTreeMap::new();
    for (key, value) in headers {
        let lower = key.to_ascii_lowercase();
        if lower.starts_with("x-goat-internal-") {
            continue;
        }
        let redacted = is_webhook_credential_name(&lower)
            || signature_header.is_some_and(|sig| lower.eq_ignore_ascii_case(sig));
        scrubbed.insert(
            lower,
            if redacted {
                REDACTED_WEBHOOK_CREDENTIAL.to_owned()
            } else {
                value.clone()
            },
        );
    }
    scrubbed
}

/// Redact credential query parameter values while preserving parameter names and non-secret values.
pub fn scrub_webhook_query(query: &str) -> String {
    if query.is_empty() {
        return String::new();
    }
    query
        .split('&')
        .map(|part| {
            let Some((name, _)) = part.split_once('=') else {
                return part.to_owned();
            };
            let decoded = url::form_urlencoded::parse(name.as_bytes())
                .next()
                .map(|(k, _)| k.into_owned())
                .unwrap_or_else(|| name.to_owned());
            if is_webhook_credential_name(&decoded) || is_webhook_credential_name(name) {
                format!("{name}={REDACTED_WEBHOOK_CREDENTIAL}")
            } else {
                part.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("&")
}

pub(super) fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}
