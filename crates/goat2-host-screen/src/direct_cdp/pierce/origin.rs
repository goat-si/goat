//! Sensitive-origin host fencing shared with the desktop's `sensitiveOriginHosts.ts`.

/// The same hosts as the desktop's sensitiveOriginHosts.ts (a test compares them).
pub(super) const SENSITIVE_HOST_SUFFIXES: &[&str] = &[
    "accounts.google.com",
    "login.microsoftonline.com",
    "login.live.com",
    "appleid.apple.com",
    "idmsa.apple.com",
    "auth0.com",
    "okta.com",
    "oktapreview.com",
    "onelogin.com",
    "duo.com",
    "duosecurity.com",
    "nid.naver.com",
    "accounts.kakao.com",
    "kauth.kakao.com",
    "stripe.com",
    "stripe.network",
    "paypal.com",
    "braintreegateway.com",
    "adyen.com",
    "checkout.com",
    "square.com",
    "squareup.com",
    "cardinalcommerce.com",
    "pay.google.com",
    "tosspayments.com",
    "inicis.com",
    "kginicis.com",
    "nicepay.co.kr",
    "kcp.co.kr",
    "danal.co.kr",
    "kakaopay.com",
    "pay.kakao.com",
    "pay.naver.com",
    "payco.com",
    "iamport.kr",
    "portone.io",
    "1password.com",
    "bitwarden.com",
    "lastpass.com",
    "dashlane.com",
    "keepersecurity.com",
    "nordpass.com",
    "roboform.com",
    "enpass.io",
    "recaptcha.net",
    "hcaptcha.com",
    "challenges.cloudflare.com",
    "arkoselabs.com",
    "funcaptcha.com",
    "niceid.co.kr",
    "kmcert.com",
    "sci.co.kr",
    "passauth.co.kr",
];

pub(crate) fn is_sensitive_origin(url_str: &str, blocked_hosts: &[String]) -> bool {
    let Ok(parsed) = url::Url::parse(url_str) else {
        return true;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return true;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return true;
    }
    let Some(raw_host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        return true;
    };
    let host = raw_host.trim_end_matches('.');
    if host.is_empty() {
        return true;
    }
    if goat2_contracts::blocked_browser_hosts::url_is_blocked(url_str, blocked_hosts) {
        return true;
    }
    if goat2_host_secrets::blocked_hosts::is_blocked_host(host).is_some() {
        return true;
    }
    if super::super::redact::has_sensitive_host_label(host) {
        return true;
    }
    SENSITIVE_HOST_SUFFIXES
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
}
