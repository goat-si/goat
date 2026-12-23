//! The login service's HTTP client (contract "Accounts", "Login service"): device flow, Apple sign-in, identity
//! linking, register, vouch, forget, entitlement refresh, early access and account deletion.
//!
//! Ports: `pen/internal/login/client.go` (all of it) and the request helper of `pen/internal/login/vouch.go`
//! (`Client.Vouch`). Calls take a [`Ctx`] where Go takes a `context.Context` and a `SystemTime` where Go takes a
//! `time.Time`; a Go `*ident.Identity` that may be nil is an `Option<&PenIdentity>`.
//!
//! Owner: lane P2-G (account), part `local`.

mod calls;
mod ctx;
mod device;
mod errors;
pub(crate) mod godec;
mod http;
mod types;

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::BoxFuture;
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::login::{MAX_ACCOUNT_ID_BYTES, normalize_early_access_code};

pub use ctx::{Cancel, Ctx, CtxError};
pub use errors::{
    ClientError, ConflictError, DeviceLimitError, DisplacedError, FleetResetError, HTTPError,
    Sentinel, VouchError, fleet_reset_code, parse_conflict_error,
};
pub use godec::unmarshal_string_fields;
pub use http::BODY_LIMIT;
pub use types::{
    Account, AccountIdentity, Capabilities, DeleteAccountResponse, EarlyAccessStatus,
    EntitlementRefreshResult, FleetResetResult, Key, OfferedMember, OfferedMesh, RegisterResult,
    Start, Token, VouchResult,
};

#[cfg(test)]
pub(crate) fn unmarshal_token_for_tests(body: &str) -> Result<Token, String> {
    let (t, r) = godec::unmarshal::<Token>(body.as_bytes());
    r.map(|()| t)
}

/// `login.DefaultURL`: the production GOAT 2 login service.
pub const DEFAULT_URL: &str = "https://auth.trygoat.ai";

static DEFAULT_URL_FORBIDDEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Tests: from now on this process never sends a request to [`DEFAULT_URL`]'s host (a test that would reach the
/// production login service panics before it connects). This crate's own unit tests always refuse it; integration and
/// CLI tests call this from their helpers.
pub fn forbid_default_url_for_tests() {
    DEFAULT_URL_FORBIDDEN.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Panics when a test is about to reach the production login service (see [`forbid_default_url_for_tests`]).
pub(crate) fn check_not_production(url: &url::Url) {
    if !(cfg!(test) || DEFAULT_URL_FORBIDDEN.load(std::sync::atomic::Ordering::SeqCst)) {
        return;
    }
    let prod = url::Url::parse(DEFAULT_URL).ok();
    let prod_host = prod.as_ref().and_then(url::Url::host_str);
    assert!(
        url.host_str().is_none() || url.host_str() != prod_host,
        "a test reached the production login service ({url}); pass a logintest or scripted loginUrl"
    );
}
/// `login.FleetResetHelpURL`: where a person reaches GOAT support privately.
pub const FLEET_RESET_HELP_URL: &str = "https://trygoat.ai/privacy-policy/#operator";
/// `login.IntentLogin`: an ordinary sign-in (also "").
pub const INTENT_LOGIN: &str = "login";
/// `login.IntentFleetReset`: a sign-in whose page also confirms that the account's fleet may be replaced; only such a
/// sign-in may ask for a fleet reset, and it does nothing else.
pub const INTENT_FLEET_RESET: &str = "fleet_reset";
/// `login.FleetResetConfirmPhrase`: what a person types to replace the account's fleet; the service asks for it too.
pub const FLEET_RESET_CONFIRM_PHRASE: &str = "RESET FLEET";

/// `login.ValidIntent`.
pub fn valid_intent(s: &str) -> bool {
    matches!(s, "" | INTENT_LOGIN | INTENT_FLEET_RESET)
}
/// `login.Skew`: the clock skew an assertion is allowed (seconds).
pub const SKEW_SECS: i64 = goat2_pen_proto::login::ASSERTION_SKEW_SECS;

/// `login.FleetResetHelp`: the way on when the account's fleet registration `mesh_id` is in the way.
pub fn fleet_reset_help(mesh_id: &str) -> String {
    format!(
        "email GOAT support from the account's address (contact: {FLEET_RESET_HELP_URL}) and ask for the account's fleet registration (mesh {mesh_id}) to be reset rather than the account deleted"
    )
}

/// `login.NoServiceYet`.
pub const NO_SERVICE_YET: &str = "No login service URL is set; pass --login-url <https://...>";
/// `http.Client.Timeout` of [`Client::new`].
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
/// `pollAnswerTimeout`: bounds one poll whose wait deadline passed while it was out.
pub const POLL_ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

/// Waits between polls (Go's `Client.After`; `tokio::time::sleep` when unset).
pub type AfterFn = Arc<dyn Fn(Duration) -> BoxFuture<'static, ()> + Send + Sync>;

/// `Client`: calls one login service.
#[derive(Clone)]
pub struct Client {
    /// The service's base URL, trailing slashes trimmed.
    pub url: String,
    /// `http.Client.Timeout`.
    pub timeout: Duration,
    /// `After`.
    pub after: Option<AfterFn>,
    tls: Arc<rustls::ClientConfig>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("url", &self.url)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// `New`: a client for the service at `raw_url`. Redirects are refused, so Bearer tokens, Ed25519 proofs and
    /// invite codes never reach another origin or drop to plain HTTP.
    pub fn new(raw_url: &str) -> Self {
        Client {
            url: raw_url.trim_end_matches('/').to_owned(),
            timeout: HTTP_TIMEOUT,
            after: None,
            tls: goat2_pen_net::ws::default_tls(),
        }
    }

    /// The same client with other TLS settings (tests trust their own roots).
    pub fn with_tls(mut self, tls: Arc<rustls::ClientConfig>) -> Self {
        self.tls = tls;
        self
    }

    pub(crate) async fn send(
        &self,
        ctx: &Ctx,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
        headers: Vec<(&'static str, String)>,
    ) -> Result<http::Answer, ClientError> {
        let json = match body {
            Some(b) => Some(
                goat2_pen_proto::control::goencode::marshal(&b)
                    .map_err(|e| ClientError::other(e.to_string()))?,
            ),
            None => None,
        };
        let url = format!("{}{path}", self.url);
        http::round_trip(
            ctx,
            &self.tls,
            http::Exchange {
                method,
                url: &url,
                headers,
                json,
                timeout: self.timeout,
                limit: BODY_LIMIT,
            },
        )
        .await
    }

    /// One request outside the service's API with its own timeout and body limit (the push revoker's DELETE).
    #[allow(dead_code)] // reason: used by the push revoker, which the integrator wires (GOAT2_PEN_PUSH_URL)
    pub(crate) async fn plain_request(
        ctx: &Ctx,
        method: &str,
        url: &str,
        headers: Vec<(&'static str, String)>,
        timeout: Duration,
        limit: usize,
    ) -> Result<(u16, Vec<u8>), ClientError> {
        let tls = goat2_pen_net::ws::default_tls();
        let x = http::Exchange {
            method,
            url,
            headers,
            json: None,
            timeout,
            limit,
        };
        http::round_trip(ctx, &tls, x)
            .await
            .map(|a| (a.status, a.body))
    }

    /// `c.post`: a JSON POST.
    pub(crate) async fn post(
        &self,
        ctx: &Ctx,
        path: &str,
        body: serde_json::Value,
    ) -> Result<http::Answer, ClientError> {
        self.send(ctx, "POST", path, Some(body), Vec::new()).await
    }
}

/// `canSendBearerToHTTP`: https with a host, or http to localhost or a loopback IP.
pub fn can_send_bearer_to_http(raw_url: &str) -> bool {
    let Ok(u) = url::Url::parse(raw_url.trim()) else {
        return false;
    };
    match u.scheme() {
        "https" => u.host_str().is_some_and(|h| !h.is_empty()),
        "http" => is_loopback_host(&u),
        _ => false,
    }
}

/// Go's `strings.EqualFold(host, "localhost") || net.ParseIP(host).IsLoopback()`.
pub(crate) fn is_loopback_host(u: &url::Url) -> bool {
    match u.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        None => false,
    }
}

/// `strings.ToUpper`: Unicode simple upper-casing, one rune for one rune.
pub(crate) fn go_to_upper(s: &str) -> String {
    s.chars()
        .map(|c| {
            let mut up = c.to_uppercase();
            match (up.next(), up.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
        .collect()
}

/// `login.NormalizeEarlyAccessCode`.
pub fn normalize_code(code: &str) -> String {
    go_to_upper(code.trim())
}

/// `login.ValidEarlyAccessCode`: `GOAT-XXXX-XXXX` with ASCII letters and digits.
pub fn valid_early_access_code(code: &str) -> bool {
    let c = normalize_code(code);
    let b = c.as_bytes();
    if b.len() != 14 || !c.starts_with("GOAT-") || b[9] != b'-' {
        return false;
    }
    b[5..9]
        .iter()
        .chain(&b[10..14])
        .all(u8::is_ascii_alphanumeric)
}

/// `login.ValidAccountID`: 1 to 128 bytes, first `[A-Za-z0-9]`, then `[A-Za-z0-9._:-]`, no "..".
pub fn valid_account_id(id: &str) -> bool {
    let b = id.as_bytes();
    if b.is_empty() || b.len() > MAX_ACCOUNT_ID_BYTES {
        return false;
    }
    if !b[0].is_ascii_alphanumeric() || id.contains("..") {
        return false;
    }
    b[1..]
        .iter()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b':'))
}

/// `now.UnixMilli()`.
pub(crate) fn go_unix_ms(now: SystemTime) -> i64 {
    match now.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

/// `uint64(now.UnixMilli())`.
pub(crate) fn unix_ms(now: SystemTime) -> u64 {
    go_unix_ms(now) as u64
}

/// `ed25519.Sign(id.SignPriv, msg)`, base64url.
pub(crate) fn proof(id: &PenIdentity, msg: &[u8]) -> Result<String, ClientError> {
    id.sign_ed25519(msg)
        .map(|sig| encode_b64url(&sig))
        .map_err(|e| ClientError::other(e.to_string()))
}

/// The early-access message signs the normalized code; the protocol crate normalizes ASCII only, which every valid
/// code is.
pub(crate) fn redeem_code(code: &str) -> String {
    normalize_early_access_code(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test that would reach the production login service panics before it connects (this crate's unit tests
    /// always; integration and CLI tests through `forbid_default_url_for_tests`).
    #[tokio::test]
    #[should_panic(expected = "a test reached the production login service")]
    async fn tests_never_reach_the_production_login_service() {
        let _ = Client::new(DEFAULT_URL).keys(&Ctx::background()).await;
    }

    #[test]
    fn bearer_rules_and_code_formats() {
        assert!(can_send_bearer_to_http("https://auth.trygoat.ai"));
        assert!(can_send_bearer_to_http(" http://LOCALHOST:8080/x "));
        assert!(can_send_bearer_to_http("http://127.0.0.1:1"));
        assert!(can_send_bearer_to_http("http://[::1]:1"));
        assert!(!can_send_bearer_to_http("http://example.com"));
        assert!(!can_send_bearer_to_http("ftp://localhost"));
        assert!(!can_send_bearer_to_http("not a url"));
        assert!(valid_early_access_code(" goat-ab12-cd34 "));
        assert!(!valid_early_access_code("GOAT-AB12-CD3"));
        assert!(!valid_early_access_code("GOAT-AB1!-CD34"));
        assert!(!valid_early_access_code("GOAT-\u{df}\u{df}AA-CD34"));
        assert_eq!(normalize_code(" goat-\u{df}x "), "GOAT-\u{df}X");
        assert!(valid_account_id("acct_1.2:3-x"));
        assert!(!valid_account_id("_acct"));
        assert!(!valid_account_id("a..b"));
        assert!(!valid_account_id(&"a".repeat(129)));
        assert_eq!(Client::new("http://h//").url, "http://h");
        assert_eq!(unix_ms(UNIX_EPOCH + Duration::from_millis(5)), 5);
    }
}
