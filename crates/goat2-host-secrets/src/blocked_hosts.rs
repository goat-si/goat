//! Immutable, fail-closed host blocklist for human-only origins.
//!
//! Automated browser actions, WebMCP calls, secret fills, and passkey assertions
//! must never execute against identity-provider sign-in surfaces or payment and
//! checkout processors. Any match—or any malformed target—fails closed with a
//! value-free [`HumanHandoffSignal`] instructing the caller to pause and hand off
//! to the user via `handoff.create`.

use std::fmt;

use serde::{Deserialize, Serialize};
use url::{Host, Url};

/// Wire status emitted whenever a blocked or malformed target requires human handoff.
pub const NEEDS_HUMAN_STATUS: &str = "needs_human";

/// Wire error code emitted when a target violates the immutable host blocklist.
pub const BLOCKED_HOST_CODE: &str = "blocked_host";

/// Exact count of immutable payment and checkout host rules.
pub const PAYMENT_HOST_COUNT: usize = 23;

const INVALID_URL_RULE: &str = "invalid_url";
const MAX_DECODE_PASSES: usize = 3;

const GITHUB_AUTH_PATHS: &[&str] = &[
    "/login",
    "/session",
    "/sessions",
    "/oauth",
    "/password_reset",
    "/signup",
];

const GITLAB_AUTH_PATHS: &[&str] = &["/users/sign_in", "/users/auth", "/oauth", "/users/password"];

const FACEBOOK_AUTH_PATHS: &[&str] = &["/login", "/checkpoint", "/recover", "/dialog/oauth"];

/// Classification of why a target was blocked by the host policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedHostCategory {
    IdentityProvider,
    PaymentCheckout,
    MalformedTarget,
}

/// Automated action kind being evaluated against the host blocklist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedActionKind {
    BrowserAutomation,
    WebMcp,
    SecretFill,
    PasskeyAssertion,
}

impl BlockedActionKind {
    const fn is_credential_action(self) -> bool {
        matches!(self, Self::SecretFill | Self::PasskeyAssertion)
    }
}

/// Matching scope for a static [`BlockedHostRule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostMatchScope {
    /// Block every automated action on the matching host.
    AllActions,
    /// Block all actions on the listed auth path prefixes, and unconditionally block
    /// credential actions (`SecretFill` and `PasskeyAssertion`) on any path of the host.
    AuthPathsOrCredentialActions(&'static [&'static str]),
}

/// A single immutable entry in the host blocklist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockedHostRule {
    pub host: &'static str,
    pub include_subdomains: bool,
    pub category: BlockedHostCategory,
    pub scope: HostMatchScope,
}

const fn idp_rule(host: &'static str, include_subdomains: bool) -> BlockedHostRule {
    BlockedHostRule {
        host,
        include_subdomains,
        category: BlockedHostCategory::IdentityProvider,
        scope: HostMatchScope::AllActions,
    }
}

const fn idp_scoped_rule(host: &'static str, paths: &'static [&'static str]) -> BlockedHostRule {
    BlockedHostRule {
        host,
        include_subdomains: false,
        category: BlockedHostCategory::IdentityProvider,
        scope: HostMatchScope::AuthPathsOrCredentialActions(paths),
    }
}

const fn payment_rule(host: &'static str) -> BlockedHostRule {
    BlockedHostRule {
        host,
        include_subdomains: true,
        category: BlockedHostCategory::PaymentCheckout,
        scope: HostMatchScope::AllActions,
    }
}

/// Immutable identity-provider sign-in host rules.
pub const IDENTITY_PROVIDER_HOSTS: &[BlockedHostRule] = &[
    // Google
    idp_rule("accounts.google.com", true),
    idp_rule("myaccount.google.com", true),
    idp_rule("signin.google.com", true),
    idp_rule("accounts.youtube.com", true),
    // Apple
    idp_rule("appleid.apple.com", true),
    idp_rule("idmsa.apple.com", true),
    idp_rule("account.apple.com", true),
    // Microsoft
    idp_rule("login.microsoft.com", true),
    idp_rule("login.microsoftonline.com", true),
    idp_rule("login.live.com", true),
    idp_rule("account.live.com", true),
    idp_rule("login.windows.net", true),
    idp_rule("account.microsoft.com", true),
    // Okta
    idp_rule("okta.com", true),
    idp_rule("oktapreview.com", true),
    idp_rule("okta-emea.com", true),
    // Auth0
    idp_rule("auth0.com", true),
    // OneLogin / Duo / Ping
    idp_rule("onelogin.com", true),
    idp_rule("duosecurity.com", true),
    idp_rule("pingone.com", true),
    idp_rule("pingidentity.com", true),
    // AWS
    idp_rule("signin.aws.amazon.com", true),
    idp_rule("awsapps.com", true),
    // GitHub / GitLab / Facebook (path-scoped for browsing, unconditional for credential actions)
    idp_scoped_rule("github.com", GITHUB_AUTH_PATHS),
    idp_scoped_rule("www.github.com", GITHUB_AUTH_PATHS),
    idp_scoped_rule("gitlab.com", GITLAB_AUTH_PATHS),
    idp_scoped_rule("www.gitlab.com", GITLAB_AUTH_PATHS),
    idp_scoped_rule("facebook.com", FACEBOOK_AUTH_PATHS),
    idp_scoped_rule("www.facebook.com", FACEBOOK_AUTH_PATHS),
    idp_scoped_rule("m.facebook.com", FACEBOOK_AUTH_PATHS),
    // Atlassian / Salesforce / dedicated auth endpoints
    idp_rule("id.atlassian.com", true),
    idp_rule("auth.atlassian.com", true),
    idp_rule("login.salesforce.com", true),
    idp_rule("accounts.shopify.com", true),
    idp_rule("login.yahoo.com", true),
    idp_rule("id.twitch.tv", true),
    idp_rule("accounts.firefox.com", true),
    idp_rule("auth.openai.com", true),
    idp_rule("auth.anthropic.com", true),
];

/// Immutable list of 23 payment and checkout hosts blocked for all automated actions.
pub const PAYMENT_CHECKOUT_HOSTS: [BlockedHostRule; PAYMENT_HOST_COUNT] = [
    payment_rule("stripe.com"),
    payment_rule("paypal.com"),
    payment_rule("adyen.com"),
    payment_rule("squareup.com"),
    payment_rule("braintreegateway.com"),
    payment_rule("tosspayments.com"),
    payment_rule("kakaopay.com"),
    payment_rule("pay.naver.com"),
    payment_rule("applepay.cdn-apple.com"),
    payment_rule("pay.google.com"),
    payment_rule("pay.amazon.com"),
    payment_rule("checkout.shopify.com"),
    payment_rule("klarna.com"),
    payment_rule("affirm.com"),
    payment_rule("afterpay.com"),
    payment_rule("worldpay.com"),
    payment_rule("checkout.com"),
    payment_rule("razorpay.com"),
    payment_rule("mollie.com"),
    payment_rule("paddle.com"),
    payment_rule("authorize.net"),
    payment_rule("alipay.com"),
    payment_rule("pay.weixin.qq.com"),
];

/// Value-free signal returned whenever an automated action hits a human-only or invalid target.
///
/// Never includes URL userinfo, paths, query strings, fragments, or credential payloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HumanHandoffSignal {
    pub status: String,
    pub code: String,
    pub category: BlockedHostCategory,
    pub action: BlockedActionKind,
    pub matched_rule: String,
    pub origin: Option<String>,
    pub reason: String,
}

impl HumanHandoffSignal {
    fn from_rule(
        rule: &BlockedHostRule,
        action: BlockedActionKind,
        origin: Option<String>,
    ) -> Self {
        Self {
            status: NEEDS_HUMAN_STATUS.to_owned(),
            code: BLOCKED_HOST_CODE.to_owned(),
            category: rule.category,
            action,
            matched_rule: rule.host.to_owned(),
            origin,
            reason: reason_for_category(rule.category).to_owned(),
        }
    }

    fn malformed(action: BlockedActionKind) -> Self {
        Self {
            status: NEEDS_HUMAN_STATUS.to_owned(),
            code: BLOCKED_HOST_CODE.to_owned(),
            category: BlockedHostCategory::MalformedTarget,
            action,
            matched_rule: INVALID_URL_RULE.to_owned(),
            origin: None,
            reason: reason_for_category(BlockedHostCategory::MalformedTarget).to_owned(),
        }
    }
}

impl fmt::Display for HumanHandoffSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}): rule '{}' blocked {:?} - {}",
            self.status, self.code, self.matched_rule, self.action, self.reason
        )
    }
}

/// Decision produced by evaluating a target URL against the immutable host blocklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostAccessDecision {
    Allowed,
    Blocked(HumanHandoffSignal),
}

impl HostAccessDecision {
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allowed)
    }

    pub fn is_blocked(&self) -> bool {
        matches!(self, Self::Blocked(_))
    }

    #[allow(clippy::result_large_err)]
    pub fn into_result(self) -> Result<(), HumanHandoffSignal> {
        match self {
            Self::Allowed => Ok(()),
            Self::Blocked(signal) => Err(signal),
        }
    }
}

/// Iterate over every static rule in the immutable host blocklist.
pub fn all_rules() -> impl Iterator<Item = &'static BlockedHostRule> {
    PAYMENT_CHECKOUT_HOSTS
        .iter()
        .chain(IDENTITY_PROVIDER_HOSTS.iter())
}

/// Evaluate `raw_url` for `action` against the immutable IdP and payment blocklists.
///
/// Fails closed on empty, unparseable, non-HTTP(S), or hostless URLs.
pub fn evaluate_url(raw_url: &str, action: BlockedActionKind) -> HostAccessDecision {
    let trimmed = raw_url.trim();
    let Ok(url) = Url::parse(trimmed) else {
        return HostAccessDecision::Blocked(HumanHandoffSignal::malformed(action));
    };

    if !matches!(url.scheme(), "http" | "https") {
        return HostAccessDecision::Blocked(HumanHandoffSignal::malformed(action));
    }

    let Some(raw_host) = url.host_str() else {
        return HostAccessDecision::Blocked(HumanHandoffSignal::malformed(action));
    };

    let Some(host) = canonicalize_host(raw_host) else {
        return HostAccessDecision::Blocked(HumanHandoffSignal::malformed(action));
    };

    let origin = canonical_origin(&url);
    let raw_path = url.path();

    for rule in all_rules() {
        if !host_matches_rule(&host, rule) {
            continue;
        }
        let blocked = match rule.scope {
            HostMatchScope::AllActions => true,
            HostMatchScope::AuthPathsOrCredentialActions(prefixes) => {
                action.is_credential_action() || path_matches_any_prefix(raw_path, prefixes)
            }
        };
        if blocked {
            return HostAccessDecision::Blocked(HumanHandoffSignal::from_rule(
                rule, action, origin,
            ));
        }
    }

    HostAccessDecision::Allowed
}

/// Enforce that `raw_url` is permitted for `action`, returning `Err(HumanHandoffSignal)` if blocked.
#[allow(clippy::result_large_err)]
pub fn enforce_url_allowed(
    raw_url: &str,
    action: BlockedActionKind,
) -> Result<(), HumanHandoffSignal> {
    evaluate_url(raw_url, action).into_result()
}

/// Check a bare hostname against all unconditional IdP and payment rules.
///
/// Normalizes lowercase ASCII, trailing dots, and IDNA punycode. Fails closed by returning
/// `Some(BlockedHostCategory::MalformedTarget)` when `host` is empty or malformed.
///
/// Note: this helper checks unconditional host rules only. Browser, WebMCP, and secret-fill
/// callers must use [`evaluate_url`] or [`enforce_url_allowed`] (which also enforce path-scoped
/// and credential-only rules), and passkey callers must also check [`evaluate_passkey_rp_id`].
pub fn is_blocked_host(host: &str) -> Option<BlockedHostCategory> {
    let Some(canonical) = parse_and_canonicalize_bare_host(host) else {
        return Some(BlockedHostCategory::MalformedTarget);
    };

    for rule in all_rules() {
        if matches!(rule.scope, HostMatchScope::AllActions) && host_matches_rule(&canonical, rule) {
            return Some(rule.category);
        }
    }

    None
}

/// Evaluate a WebAuthn Relying Party Identifier (`rp_id`) against the immutable IdP and payment
/// blocklists.
///
/// Blocks `rp_id` if:
/// 1. `https://{rp_id}` matches any IdP or payment rule for [`BlockedActionKind::PasskeyAssertion`], OR
/// 2. any immutable IdP or payment rule host equals `rp_id` or is a subdomain of `rp_id`
///    (preventing parent-domain RP IDs such as `google.com` + `https://www.google.com` from
///    asserting an identity-provider account passkey scoped to `accounts.google.com`).
pub fn evaluate_passkey_rp_id(rp_id: &str) -> HostAccessDecision {
    let Some(canonical) = parse_and_canonicalize_bare_host(rp_id) else {
        return HostAccessDecision::Blocked(HumanHandoffSignal::malformed(
            BlockedActionKind::PasskeyAssertion,
        ));
    };

    let rp_origin = format!("https://{canonical}");
    if let HostAccessDecision::Blocked(signal) =
        evaluate_url(&rp_origin, BlockedActionKind::PasskeyAssertion)
    {
        return HostAccessDecision::Blocked(signal);
    }

    for rule in IDENTITY_PROVIDER_HOSTS
        .iter()
        .chain(PAYMENT_CHECKOUT_HOSTS.iter())
    {
        if host_is_same_or_subdomain(rule.host, &canonical) {
            return HostAccessDecision::Blocked(HumanHandoffSignal::from_rule(
                rule,
                BlockedActionKind::PasskeyAssertion,
                Some(rp_origin),
            ));
        }
    }

    HostAccessDecision::Allowed
}

fn host_is_same_or_subdomain(candidate: &str, ancestor: &str) -> bool {
    if candidate == ancestor {
        return true;
    }
    candidate.len() > ancestor.len()
        && candidate.ends_with(ancestor)
        && candidate.as_bytes()[candidate.len() - ancestor.len() - 1] == b'.'
}

const fn reason_for_category(category: BlockedHostCategory) -> &'static str {
    match category {
        BlockedHostCategory::IdentityProvider => {
            "This identity provider sign-in origin is human-only and cannot be automated. Pause and hand off to the user via handoff.create."
        }
        BlockedHostCategory::PaymentCheckout => {
            "This payment or checkout origin is human-only and cannot be automated. Pause and hand off to the user via handoff.create."
        }
        BlockedHostCategory::MalformedTarget => {
            "The target URL is missing, malformed, or uses a disallowed scheme. Verify the target or hand off to the user via handoff.create."
        }
    }
}

fn canonical_origin(url: &Url) -> Option<String> {
    let serialized = url.origin().ascii_serialization();
    if serialized == "null" {
        None
    } else {
        Some(serialized)
    }
}

fn canonicalize_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 {
        return None;
    }
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return Some(trimmed.to_ascii_lowercase());
    }
    if trimmed
        .bytes()
        .any(|b| b <= 0x20 || b == 0x7f || matches!(b, b'/' | b'\\' | b'?' | b'#' | b'@' | b':'))
    {
        return None;
    }
    if trimmed.split('.').any(str::is_empty) {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn parse_and_canonicalize_bare_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 {
        return None;
    }
    if trimmed
        .bytes()
        .any(|b| b <= 0x20 || b == 0x7f || matches!(b, b'/' | b'\\' | b'?' | b'#' | b'@'))
    {
        return None;
    }
    let parsed = Host::parse(trimmed).ok()?;
    match parsed {
        Host::Domain(domain) => canonicalize_host(&domain),
        Host::Ipv4(addr) => Some(addr.to_string()),
        Host::Ipv6(addr) => Some(format!("[{addr}]")),
    }
}

fn host_matches_rule(host: &str, rule: &BlockedHostRule) -> bool {
    if host == rule.host {
        return true;
    }
    if !rule.include_subdomains {
        return false;
    }
    host.len() > rule.host.len()
        && host.ends_with(rule.host)
        && host.as_bytes()[host.len() - rule.host.len() - 1] == b'.'
}

fn path_matches_any_prefix(raw_path: &str, prefixes: &[&str]) -> bool {
    let normalized_raw = normalize_path_segments(raw_path);
    if prefixes
        .iter()
        .any(|prefix| path_matches_prefix(&normalized_raw, prefix))
    {
        return true;
    }

    let mut current = raw_path.to_owned();
    for _ in 0..MAX_DECODE_PASSES {
        let (decoded, changed) = percent_decode_once(&current);
        if !changed {
            break;
        }
        let normalized_decoded = normalize_path_segments(&decoded);
        if prefixes
            .iter()
            .any(|prefix| path_matches_prefix(&normalized_decoded, prefix))
        {
            return true;
        }
        current = decoded;
    }

    false
}

fn path_matches_prefix(normalized_path: &str, prefix: &str) -> bool {
    let Some(rest) = normalized_path.strip_prefix(prefix) else {
        return false;
    };
    rest.is_empty() || rest.starts_with('/') || rest.starts_with(';')
}

fn normalize_path_segments(path: &str) -> String {
    let mut segments: Vec<String> = Vec::new();
    for raw_seg in path.split(['/', '\\']) {
        if raw_seg.is_empty() || raw_seg == "." {
            continue;
        }
        if raw_seg == ".." {
            segments.pop();
            continue;
        }
        segments.push(raw_seg.to_ascii_lowercase());
    }
    if segments.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", segments.join("/"))
    }
}

fn percent_decode_once(input: &str) -> (String, bool) {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut changed = false;
    let mut idx = 0;

    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_value(bytes[idx + 1]), hex_value(bytes[idx + 2]))
        {
            out.push((hi << 4) | lo);
            changed = true;
            idx += 3;
            continue;
        }
        out.push(bytes[idx]);
        idx += 1;
    }

    (String::from_utf8_lossy(&out).into_owned(), changed)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    const ALL_ACTIONS: [BlockedActionKind; 4] = [
        BlockedActionKind::BrowserAutomation,
        BlockedActionKind::WebMcp,
        BlockedActionKind::SecretFill,
        BlockedActionKind::PasskeyAssertion,
    ];

    #[test]
    fn payment_host_list_has_exact_23_unique_valid_entries_and_blocks_all_actions() {
        assert_eq!(PAYMENT_CHECKOUT_HOSTS.len(), 23);
        assert_eq!(PAYMENT_CHECKOUT_HOSTS.len(), PAYMENT_HOST_COUNT);

        let mut seen = HashSet::new();
        for rule in PAYMENT_CHECKOUT_HOSTS {
            assert_eq!(rule.category, BlockedHostCategory::PaymentCheckout);
            assert_eq!(rule.scope, HostMatchScope::AllActions);
            assert!(rule.include_subdomains);
            assert_eq!(rule.host, rule.host.to_ascii_lowercase());
            assert!(!rule.host.starts_with('.') && !rule.host.ends_with('.'));
            assert!(rule.host.contains('.'));
            assert!(
                seen.insert(rule.host),
                "duplicate payment host rule: {}",
                rule.host
            );

            assert_eq!(
                is_blocked_host(rule.host),
                Some(BlockedHostCategory::PaymentCheckout)
            );
            assert_eq!(
                is_blocked_host(&format!("checkout.{}", rule.host)),
                Some(BlockedHostCategory::PaymentCheckout)
            );

            for url in [
                format!("https://{}/pay", rule.host),
                format!("https://checkout.{}/session", rule.host),
            ] {
                for action in ALL_ACTIONS {
                    let decision = evaluate_url(&url, action);
                    assert!(decision.is_blocked(), "expected {url} to block {action:?}");
                    let err = decision.into_result().unwrap_err();
                    assert_eq!(err.status, NEEDS_HUMAN_STATUS);
                    assert_eq!(err.code, BLOCKED_HOST_CODE);
                    assert_eq!(err.category, BlockedHostCategory::PaymentCheckout);
                    assert_eq!(err.action, action);
                    assert_eq!(err.matched_rule, rule.host);
                    assert!(err.reason.contains("handoff.create"));
                }
            }
        }
    }

    #[test]
    fn major_identity_providers_are_blocked() {
        let blocked_urls = [
            (
                "https://accounts.google.com/o/oauth2/auth",
                "accounts.google.com",
            ),
            (
                "https://myaccount.google.com/security",
                "myaccount.google.com",
            ),
            ("https://signin.google.com/v2", "signin.google.com"),
            (
                "https://appleid.apple.com/auth/authorize",
                "appleid.apple.com",
            ),
            (
                "https://idmsa.apple.com/IDMSWebAuth/signin",
                "idmsa.apple.com",
            ),
            ("https://account.apple.com/sign-in", "account.apple.com"),
            (
                "https://login.microsoftonline.com/common/oauth2/authorize",
                "login.microsoftonline.com",
            ),
            ("https://login.live.com/login.srf", "login.live.com"),
            ("https://account.live.com/proofs/Manage", "account.live.com"),
            (
                "https://login.windows.net/common/wsfed",
                "login.windows.net",
            ),
            (
                "https://account.microsoft.com/profile",
                "account.microsoft.com",
            ),
            ("https://acme.okta.com/login/login.htm", "okta.com"),
            ("https://acme.oktapreview.com/app/sso", "oktapreview.com"),
            ("https://acme.okta-emea.com/login", "okta-emea.com"),
            ("https://tenant.us.auth0.com/authorize", "auth0.com"),
            ("https://acme.onelogin.com/login", "onelogin.com"),
            (
                "https://api-1234.duosecurity.com/frame/prompt",
                "duosecurity.com",
            ),
            ("https://auth.pingone.com/as/authorize", "pingone.com"),
            ("https://sso.pingidentity.com/idp/SSO", "pingidentity.com"),
            (
                "https://us-east-1.signin.aws.amazon.com/oauth",
                "signin.aws.amazon.com",
            ),
            ("https://acme.awsapps.com/start", "awsapps.com"),
            ("https://id.atlassian.com/login", "id.atlassian.com"),
            ("https://auth.atlassian.com/authorize", "auth.atlassian.com"),
            ("https://login.salesforce.com/", "login.salesforce.com"),
            (
                "https://accounts.shopify.com/lookup",
                "accounts.shopify.com",
            ),
            ("https://login.yahoo.com/", "login.yahoo.com"),
            ("https://id.twitch.tv/oauth2/authorize", "id.twitch.tv"),
            (
                "https://accounts.firefox.com/signin",
                "accounts.firefox.com",
            ),
            ("https://auth.openai.com/authorize", "auth.openai.com"),
            ("https://auth.anthropic.com/login", "auth.anthropic.com"),
        ];

        for (url, expected_rule) in blocked_urls {
            for action in ALL_ACTIONS {
                let err = enforce_url_allowed(url, action).unwrap_err();
                assert_eq!(err.status, NEEDS_HUMAN_STATUS);
                assert_eq!(err.category, BlockedHostCategory::IdentityProvider);
                assert_eq!(err.matched_rule, expected_rule, "url={url}");
            }
        }
    }

    #[test]
    fn github_and_gitlab_scope_auth_paths_and_credential_actions() {
        // Normal repo browsing is allowed for browser automation and WebMCP.
        for allowed_url in [
            "https://github.com/org/repo",
            "https://github.com/org/repo/issues/42",
            "https://github.com/login-docs",
            "https://github.com/org/repo/login",
            "https://gitlab.com/org/project",
            "https://gitlab.com/users/sign_in_help",
        ] {
            assert!(
                evaluate_url(allowed_url, BlockedActionKind::BrowserAutomation).is_allowed(),
                "expected {allowed_url} to be allowed for BrowserAutomation"
            );
            assert!(
                evaluate_url(allowed_url, BlockedActionKind::WebMcp).is_allowed(),
                "expected {allowed_url} to be allowed for WebMcp"
            );
            // Credential actions remain unconditionally blocked on github.com / gitlab.com.
            for cred_action in [
                BlockedActionKind::SecretFill,
                BlockedActionKind::PasskeyAssertion,
            ] {
                let err = enforce_url_allowed(allowed_url, cred_action).unwrap_err();
                assert_eq!(err.category, BlockedHostCategory::IdentityProvider);
                assert_eq!(err.status, NEEDS_HUMAN_STATUS);
            }
        }

        // Auth paths are blocked for all actions, including double-slash and percent-encoded tricks.
        for blocked_auth_url in [
            "https://github.com/login",
            "https://github.com/LOGIN",
            "https://github.com/login/oauth/authorize",
            "https://github.com/session",
            "https://github.com/sessions/two-factor",
            "https://github.com/oauth/authorize",
            "https://github.com/password_reset",
            "https://github.com/signup",
            "https://github.com//login",
            "https://github.com/%6cogin",
            "https://github.com/%256cogin",
            "https://github.com/org/%2e%2e/login",
            "https://github.com/login;jsessionid=1",
            "https://gitlab.com/users/sign_in",
            "https://gitlab.com/users/auth/saml",
            "https://gitlab.com/oauth/authorize",
            "https://gitlab.com/users/password/new",
            "https://gitlab.com//users/%73ign_in",
        ] {
            for action in ALL_ACTIONS {
                let err = enforce_url_allowed(blocked_auth_url, action).unwrap_err();
                assert_eq!(
                    err.category,
                    BlockedHostCategory::IdentityProvider,
                    "url={blocked_auth_url} action={action:?}"
                );
                assert_eq!(err.status, NEEDS_HUMAN_STATUS);
            }
        }

        // Bare host check skips path-scoped rules.
        assert_eq!(is_blocked_host("github.com"), None);
        assert_eq!(is_blocked_host("gitlab.com"), None);
    }

    #[test]
    fn lookalike_hosts_are_allowed() {
        let allowed_urls = [
            "https://evil-stripe.com/pay",
            "https://stripe.com.attacker.test/checkout",
            "https://notpaypal.com/pay",
            "https://myaccounts.google.com.evil.test/login",
            "https://myaccounts.google.com/login",
            "https://docs.example.com/billing",
            "https://www.google.com/search?q=rust",
        ];

        for url in allowed_urls {
            for action in ALL_ACTIONS {
                assert!(
                    evaluate_url(url, action).is_allowed(),
                    "lookalike/unrelated URL {url} should be allowed for {action:?}"
                );
            }
        }

        assert_eq!(is_blocked_host("evil-stripe.com"), None);
        assert_eq!(is_blocked_host("stripe.com.attacker.test"), None);
        assert_eq!(is_blocked_host("notpaypal.com"), None);
        assert_eq!(is_blocked_host("myaccounts.google.com.evil.test"), None);
    }

    #[test]
    fn canonicalization_and_malformed_url_fail_closed() {
        // Uppercase + explicit default port + query
        let err = enforce_url_allowed(
            "HTTPS://CHECKOUT.STRIPE.COM:443/pay?token=SUPERSECRET",
            BlockedActionKind::BrowserAutomation,
        )
        .unwrap_err();
        assert_eq!(err.category, BlockedHostCategory::PaymentCheckout);
        assert_eq!(err.matched_rule, "stripe.com");
        assert_eq!(err.origin.as_deref(), Some("https://checkout.stripe.com"));

        // Trailing dot
        let err = enforce_url_allowed(
            "https://accounts.google.com./signin",
            BlockedActionKind::WebMcp,
        )
        .unwrap_err();
        assert_eq!(err.category, BlockedHostCategory::IdentityProvider);
        assert_eq!(err.matched_rule, "accounts.google.com");

        // Userinfo trick
        let err = enforce_url_allowed(
            "https://example.com@checkout.stripe.com/pay",
            BlockedActionKind::BrowserAutomation,
        )
        .unwrap_err();
        assert_eq!(err.category, BlockedHostCategory::PaymentCheckout);
        assert_eq!(err.matched_rule, "stripe.com");
        assert_eq!(err.origin.as_deref(), Some("https://checkout.stripe.com"));

        // Malformed and non-HTTP(S) targets all fail closed
        for bad in [
            "",
            "   ",
            "not-a-url",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,<h1>hi</h1>",
            "ftp://example.com/file",
            "https://",
            "https://.../path",
        ] {
            for action in ALL_ACTIONS {
                let err = enforce_url_allowed(bad, action).unwrap_err();
                assert_eq!(err.status, NEEDS_HUMAN_STATUS);
                assert_eq!(err.code, BLOCKED_HOST_CODE);
                assert_eq!(err.category, BlockedHostCategory::MalformedTarget);
                assert_eq!(err.matched_rule, INVALID_URL_RULE);
                assert_eq!(err.origin, None);
            }
        }

        // Bare host helper also fails closed on empty / malformed hosts
        for bad_host in ["", "   ", "...", ".stripe.com", "a..b.com", "https://a.com"] {
            assert_eq!(
                is_blocked_host(bad_host),
                Some(BlockedHostCategory::MalformedTarget),
                "bad_host={bad_host}"
            );
        }
    }

    #[test]
    fn handoff_signal_never_leaks_query_userinfo_or_secret_canaries() {
        let urls = [
            "https://checkout.stripe.com/pay?token=SECRET_CANARY_123&code=9999",
            "https://user:PASS_CANARY@checkout.stripe.com/pay?secret=XYZ#frag_CANARY",
            "https://user:PASS_CANARY@accounts.google.com/signin?token=SECRET_CANARY_123&x=XYZ",
            "not-a-url?token=SECRET_CANARY_123&pass=PASS_CANARY&secret=XYZ",
        ];

        for url in urls {
            let signal = enforce_url_allowed(url, BlockedActionKind::SecretFill).unwrap_err();
            let debug_text = format!("{signal:?}");
            let display_text = format!("{signal}");
            let json_text = serde_json::to_string(&signal).unwrap();

            for rendered in [&debug_text, &display_text, &json_text] {
                for canary in [
                    "SECRET_CANARY_123",
                    "PASS_CANARY",
                    "XYZ",
                    "frag_CANARY",
                    "9999",
                ] {
                    assert!(
                        !rendered.contains(canary),
                        "canary {canary} leaked in rendered signal: {rendered}"
                    );
                }
            }
        }
    }

    #[test]
    fn additional_idp_and_www_scoped_hosts_are_blocked() {
        for url in [
            "https://login.microsoft.com/oauth2/authorize",
            "https://accounts.youtube.com/accounts/CheckConnection",
            "https://www.github.com/login",
            "https://www.gitlab.com/users/sign_in",
            "https://www.facebook.com/login",
            "https://m.facebook.com/checkpoint/block",
        ] {
            for action in ALL_ACTIONS {
                let err = enforce_url_allowed(url, action).unwrap_err();
                assert_eq!(err.category, BlockedHostCategory::IdentityProvider);
                assert_eq!(err.status, NEEDS_HUMAN_STATUS);
            }
        }

        // Credential actions on www.github.com and www.facebook.com are always blocked,
        // while non-auth browsing paths remain allowed.
        for host in [
            "https://www.github.com/org/repo",
            "https://www.facebook.com/publicpage",
        ] {
            assert!(evaluate_url(host, BlockedActionKind::BrowserAutomation).is_allowed());
            assert!(evaluate_url(host, BlockedActionKind::SecretFill).is_blocked());
            assert!(evaluate_url(host, BlockedActionKind::PasskeyAssertion).is_blocked());
        }
    }

    #[test]
    fn passkey_rp_id_blocks_parent_domains_of_idp_and_payment_hosts() {
        for (rp_id, expected_category) in [
            ("google.com", BlockedHostCategory::IdentityProvider),
            ("apple.com", BlockedHostCategory::IdentityProvider),
            ("microsoft.com", BlockedHostCategory::IdentityProvider),
            ("amazon.com", BlockedHostCategory::IdentityProvider),
            ("shopify.com", BlockedHostCategory::IdentityProvider),
            ("naver.com", BlockedHostCategory::PaymentCheckout),
            ("github.com", BlockedHostCategory::IdentityProvider),
            ("stripe.com", BlockedHostCategory::PaymentCheckout),
        ] {
            let err = evaluate_passkey_rp_id(rp_id).into_result().unwrap_err();
            assert_eq!(err.status, NEEDS_HUMAN_STATUS);
            assert_eq!(err.category, expected_category, "rp_id={rp_id}");
        }

        assert!(evaluate_passkey_rp_id("example.com").is_allowed());
        assert!(evaluate_passkey_rp_id("evil-google.com").is_allowed());
    }
}
