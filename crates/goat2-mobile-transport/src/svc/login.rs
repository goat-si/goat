//! Account sign-in for the phone (Go `pen/mobile/account_auth.go`, `pen/internal/login/client.go`,
//! `apps/mobile/modules/goat-pen/go/account_auth.go`): the device login (start, poll, slow down), the Apple exchange
//! and the account phone admission entry point.
//!
//! Every login request carries an Ed25519 proof from the phone's identity and no bearer. The answer's assertion must
//! verify under the login key the answer names, be for this phone's two keys, name this login service as its issuer
//! and name the answer's account. Redirects are never followed. No service text reaches an error or `Debug`.
//!
//! This module also holds the crate's one HTTPS client ([`https_request`]): one connection per request, TCP plus
//! the platform TLS (native-tls on Apple, rustls with the webpki roots elsewhere), plain `http` only to a loopback
//! host and only when the caller's policy allows it (tests).

use crate::pen::identity::{PenIdentity, encode_b64url};
use crate::pen::login::{
    Assertion, LoginKey, PROVIDER_APPLE, PROVIDER_GITHUB, PROVIDER_GOOGLE, apple_signin_message,
    poll_message, start_message,
};
use crate::pen::wire::{ChannelTag, compiled_relays};
use crate::svc::pairing::{
    BodyError, SecretString, http1_connect, json_object, read_body_capped, to_zeroizing_json,
    to_zeroizing_json_string, zeroizing_bytes,
};
use http_body_util::Full;
use hyper::header::{HeaderName, HeaderValue};
use serde::Deserialize;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use url::Url;
use zeroize::Zeroizing;

pub use crate::pen::account::{
    AccountAdmitError, AccountAdmitRequest, AccountPhoneAdmit,
    account_phone_admit as admit_account_phone,
};

/// The bound of one login request when the caller gives none (Go: 15 s).
pub const DEFAULT_LOGIN_TIMEOUT: Duration = Duration::from_secs(15);
/// The largest login service answer read (Go: 1 MiB).
pub const MAX_LOGIN_RESPONSE_BYTES: usize = 1 << 20;

mod https;

pub use https::{HttpsError, LoginPolicy};
pub(crate) use https::{
    HttpsRequest, HttpsResponse, check_origin, connect_origin, host_header, https_request,
    is_loopback_host, request_target,
};

// ---- The login service ----

/// A login service `409` code, as a closed set: no service text is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginConflict {
    AssertionUsed,
    OtherMesh,
    IdentityAlreadyLinked,
    AccountDeleting,
    EmailConflict,
    /// A code this phone does not know (no service text is kept).
    Other,
}

impl LoginConflict {
    /// Go `parseConflictError`: `error` (or `code`) mapped to its sentinel; any other code is [`Self::Other`].
    fn parse(body: &[u8]) -> Self {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Raw {
            error: String,
            code: String,
        }
        let raw: Raw = serde_json::from_slice(body).unwrap_or_default();
        let code = if raw.error.is_empty() {
            raw.code
        } else {
            raw.error
        };
        match code.as_str() {
            "assertion_used" => Self::AssertionUsed,
            "mesh_mismatch" | "other_mesh" => Self::OtherMesh,
            "identity_already_linked" | "identity_linked" => Self::IdentityAlreadyLinked,
            "account_deleting" | "deleting" => Self::AccountDeleting,
            "email_conflict" | "email_in_use" => Self::EmailConflict,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LoginServiceError {
    #[error("login: invalid login service URL")]
    InvalidUrl,
    #[error("login: unsupported provider")]
    UnsupportedProvider,
    #[error("login: Apple sign-in uses the Apple exchange, not the device flow")]
    AppleUsesSignIn,
    #[error("login: device code is required")]
    DeviceCodeRequired,
    #[error("login: too many requests; try again shortly")]
    RateLimited,
    #[error("login: the sign-in code expired")]
    Expired,
    #[error("login: the sign-in was denied")]
    Denied,
    #[error("login: conflict ({0:?})")]
    Conflict(LoginConflict),
    #[error("login: the login service answered {0}")]
    Http(u16),
    #[error("login: malformed {0} answer")]
    Malformed(&'static str),
    #[error("login: the login assertion does not verify")]
    AssertionInvalid,
    #[error("login: login assertion not bound to this device, service, or account")]
    NotBound,
    #[error("login: Apple sign-in requires the phone identity, identity token and nonce")]
    AppleInputRequired,
    #[error("login: Apple sign-in could not be verified")]
    AppleNotVerified,
    #[error("login: {0}")]
    Transport(HttpsError),
}

/// A started device login (Go `MobileDeviceLoginStart`). The device code is a credential: kept in `Zeroizing` and
/// never printed.
#[derive(Clone)]
pub struct DeviceLoginStart {
    pub provider: String,
    pub device_code: Zeroizing<String>,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in_sec: i64,
    pub interval_sec: i64,
}

impl std::fmt::Debug for DeviceLoginStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceLoginStart")
            .field("provider", &self.provider)
            .field("user_code", &self.user_code)
            .field("verification_uri", &self.verification_uri)
            .field("expires_in_sec", &self.expires_in_sec)
            .field("interval_sec", &self.interval_sec)
            .finish_non_exhaustive()
    }
}

impl DeviceLoginStart {
    /// The bridge JSON (Go `json.Marshal(MobileDeviceLoginStart)`).
    pub fn to_bridge_json(&self) -> Zeroizing<String> {
        #[derive(serde::Serialize)]
        struct Bridge<'a> {
            provider: &'a str,
            #[serde(rename = "deviceCode")]
            device_code: &'a str,
            #[serde(rename = "userCode")]
            user_code: &'a str,
            #[serde(rename = "verificationUri")]
            verification_uri: &'a str,
            #[serde(rename = "expiresInSec")]
            expires_in_sec: i64,
            #[serde(rename = "intervalSec")]
            interval_sec: i64,
        }
        to_zeroizing_json_string(&Bridge {
            provider: &self.provider,
            device_code: &self.device_code,
            user_code: &self.user_code,
            verification_uri: &self.verification_uri,
            expires_in_sec: self.expires_in_sec,
            interval_sec: self.interval_sec,
        })
    }
}

/// One machine the account's mesh offers the phone (Go `mobileOfferedMember`), with the channel's relays.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OfferedMember {
    #[serde(rename = "nodeId")]
    pub node_id: String,
    pub name: String,
    #[serde(rename = "noisePub")]
    pub noise_pub: String,
    pub relays: Vec<String>,
}

/// A verified sign-in (Go `MobileDeviceTokenResult` once signed in). The assertion and the entitlement are
/// credentials: kept in `Zeroizing` and never printed.
#[derive(Clone)]
pub struct MobileSignIn {
    pub account_id: String,
    pub sub: String,
    pub email: String,
    pub provider: String,
    pub assertion_json: Zeroizing<String>,
    pub entitlement: Zeroizing<String>,
    pub mesh_id: String,
    pub members: Vec<OfferedMember>,
}

impl std::fmt::Debug for MobileSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MobileSignIn")
            .field("account_id", &self.account_id)
            .field("provider", &self.provider)
            .field("mesh_id", &self.mesh_id)
            .field("members", &self.members.len())
            .finish_non_exhaustive()
    }
}

/// One poll of a device login.
#[derive(Debug, Clone)]
pub enum DevicePoll {
    /// Not signed in yet; `slow_down` asks for 5 s more between polls (RFC 8628, a 429).
    Pending {
        slow_down: bool,
    },
    SignedIn(MobileSignIn),
}

impl DevicePoll {
    /// The bridge JSON (Go `encodeMobileDeviceTokenResult`).
    pub fn to_bridge_json(&self) -> Zeroizing<String> {
        match self {
            Self::Pending { slow_down } => Zeroizing::new(if *slow_down {
                r#"{"pending":true,"slowDown":true}"#.to_owned()
            } else {
                r#"{"pending":true}"#.to_owned()
            }),
            Self::SignedIn(s) => s.to_bridge_json(),
        }
    }
}

impl MobileSignIn {
    /// The bridge JSON (Go `encodeMobileDeviceTokenResult`): empty strings omitted, `members` an array or `null`.
    pub fn to_bridge_json(&self) -> Zeroizing<String> {
        #[derive(serde::Serialize)]
        struct Bridge<'a> {
            pending: bool,
            #[serde(rename = "accountId", skip_serializing_if = "str::is_empty")]
            account_id: &'a str,
            #[serde(skip_serializing_if = "str::is_empty")]
            sub: &'a str,
            #[serde(skip_serializing_if = "str::is_empty")]
            email: &'a str,
            #[serde(skip_serializing_if = "str::is_empty")]
            provider: &'a str,
            #[serde(rename = "assertionJson", skip_serializing_if = "str::is_empty")]
            assertion_json: &'a str,
            #[serde(skip_serializing_if = "str::is_empty")]
            entitlement: &'a str,
            #[serde(rename = "meshId", skip_serializing_if = "str::is_empty")]
            mesh_id: &'a str,
            members: Option<&'a [OfferedMember]>,
        }
        to_zeroizing_json_string(&Bridge {
            pending: false,
            account_id: &self.account_id,
            sub: &self.sub,
            email: &self.email,
            provider: &self.provider,
            assertion_json: &self.assertion_json,
            entitlement: &self.entitlement,
            mesh_id: &self.mesh_id,
            members: (!self.members.is_empty()).then_some(self.members.as_slice()),
        })
    }
}

/// Go `slugDeviceNameForLogin`: the device name as a node name (lowercase `a-z0-9`, runs of `- _ . space` as one
/// `-`, at most 28 bytes, trimmed of `-._`), "mobile-phone" when nothing is left.
pub fn slug_device_name_for_login(raw: &str) -> String {
    let mut b = String::new();
    let mut last_dash = false;
    for r in raw.trim().to_lowercase().chars() {
        if r.is_ascii_lowercase() || r.is_ascii_digit() {
            b.push(r);
            last_dash = false;
        } else if matches!(r, '-' | '_' | '.' | ' ') && !b.is_empty() && !last_dash {
            b.push('-');
            last_dash = true;
        }
        if b.len() >= 28 {
            break;
        }
    }
    let slug = b.trim_matches(|c| matches!(c, '-' | '.' | '_'));
    if slug.is_empty() || !crate::pen::identity::valid_node_name(slug) {
        "mobile-phone".to_owned()
    } else {
        slug.to_owned()
    }
}

/// The device login poll interval after an answer: 5 s more after a slow down (RFC 8628).
pub fn next_poll_interval(interval_sec: i64, slow_down: bool) -> i64 {
    if slow_down {
        interval_sec.saturating_add(5)
    } else {
        interval_sec
    }
}

/// The login service URL as the client names it (trimmed, no trailing `/`): the issuer every assertion must name.
fn login_client_url(raw: &str, policy: LoginPolicy) -> Result<(String, Url), LoginServiceError> {
    let client = raw.trim().trim_end_matches('/').to_owned();
    let url = Url::parse(&client).map_err(|_| LoginServiceError::InvalidUrl)?;
    if url.query().is_some() || url.fragment().is_some() {
        return Err(LoginServiceError::InvalidUrl);
    }
    check_origin(&url, policy.allow_loopback_http).map_err(|_| LoginServiceError::InvalidUrl)?;
    Ok((client, url))
}

fn endpoint(client: &str, path: &str) -> Result<Url, LoginServiceError> {
    Url::parse(&format!("{client}{path}")).map_err(|_| LoginServiceError::InvalidUrl)
}

async fn post_json(
    client: &str,
    path: &str,
    json: Zeroizing<Vec<u8>>,
    timeout: Duration,
    policy: LoginPolicy,
) -> Result<HttpsResponse, LoginServiceError> {
    let url = endpoint(client, path)?;
    https_request(HttpsRequest {
        method: hyper::Method::POST,
        url: &url,
        headers: Vec::new(),
        json_body: Some(json),
        cap: MAX_LOGIN_RESPONSE_BYTES,
        timeout: if timeout.is_zero() {
            DEFAULT_LOGIN_TIMEOUT
        } else {
            timeout
        },
        allow_loopback_http: policy.allow_loopback_http,
    })
    .await
    .map_err(LoginServiceError::Transport)
}

fn sign(identity: &PenIdentity, msg: &[u8]) -> String {
    // A 32-byte seed always signs; the error is unreachable for a built identity.
    identity
        .sign_ed25519(msg)
        .map(|s| encode_b64url(&s))
        .unwrap_or_default()
}

/// Start a device login (POST `/v1/device/start`) for `provider` (`google` when empty, or `github`) bound to the
/// phone's two keys, under the slugged device name.
pub async fn start_device_login(
    identity: &PenIdentity,
    login_url: &str,
    provider: &str,
    device_name: &str,
    timeout: Duration,
    policy: LoginPolicy,
) -> Result<DeviceLoginStart, LoginServiceError> {
    let (client, _) = login_client_url(login_url, policy)?;
    let mut provider = provider.trim().to_lowercase();
    if provider.is_empty() {
        provider = PROVIDER_GOOGLE.to_owned();
    }
    if provider == PROVIDER_APPLE {
        return Err(LoginServiceError::AppleUsesSignIn);
    }
    if provider != PROVIDER_GOOGLE && provider != PROVIDER_GITHUB {
        return Err(LoginServiceError::UnsupportedProvider);
    }
    let name = slug_device_name_for_login(device_name);
    let proof = sign(
        identity,
        &start_message(identity.sign_pub(), identity.noise_pub(), &name),
    );
    #[derive(serde::Serialize)]
    struct StartBody<'a> {
        #[serde(rename = "signPub")]
        sign_pub: &'a str,
        #[serde(rename = "noisePub")]
        noise_pub: &'a str,
        name: &'a str,
        proof: &'a str,
        provider: &'a str,
    }
    let body = to_zeroizing_json(&StartBody {
        sign_pub: &identity.sign_pub_b64(),
        noise_pub: &identity.noise_pub_b64(),
        name: &name,
        proof: &proof,
        provider: &provider,
    });
    let resp = post_json(&client, "/v1/device/start", body, timeout, policy).await?;
    match resp.status {
        200 => {}
        409 => {
            return Err(LoginServiceError::Conflict(LoginConflict::parse(
                &resp.body,
            )));
        }
        429 => return Err(LoginServiceError::RateLimited),
        s => return Err(LoginServiceError::Http(s)),
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Start {
        #[serde(rename = "deviceCode")]
        device_code: SecretString,
        #[serde(rename = "userCode")]
        user_code: String,
        #[serde(rename = "verificationUri")]
        verification_uri: String,
        #[serde(rename = "verificationUriComplete")]
        verification_uri_complete: String,
        provider: String,
        interval: i64,
        #[serde(rename = "expiresIn")]
        expires_in: i64,
    }
    if !json_object(&resp.body) {
        return Err(LoginServiceError::Malformed("device/start"));
    }
    let s: Start = serde_json::from_slice(&resp.body)
        .map_err(|_| LoginServiceError::Malformed("device/start"))?;
    if s.device_code.0.is_empty() || s.user_code.is_empty() {
        return Err(LoginServiceError::Malformed("device/start"));
    }
    // Go: the client makes an interval below 1 into 2, then the phone makes one below 2 into 5.
    let mut interval = if s.interval < 1 { 2 } else { s.interval };
    if interval < 2 {
        interval = 5;
    }
    let mut verify = s.verification_uri_complete.trim().to_owned();
    if verify.is_empty() {
        verify = s.verification_uri.trim().to_owned();
    }
    if verify.is_empty() {
        verify = format!("{client}/device?code={}", s.user_code);
    }
    Ok(DeviceLoginStart {
        provider,
        device_code: s.device_code.0,
        user_code: s.user_code,
        verification_uri: verify,
        expires_in_sec: if s.expires_in <= 0 { 600 } else { s.expires_in },
        interval_sec: interval,
    })
}

/// Poll a device login once (POST `/v1/device/token`): 428 pending, 429 slow down, 410 expired, 403 denied, 409 a
/// conflict, 200 the verified sign-in.
pub async fn poll_device_token(
    identity: &PenIdentity,
    login_url: &str,
    device_code: &str,
    timeout: Duration,
    policy: LoginPolicy,
    channel: ChannelTag,
) -> Result<DevicePoll, LoginServiceError> {
    let (client, _) = login_client_url(login_url, policy)?;
    let code = device_code.trim();
    if code.is_empty() {
        return Err(LoginServiceError::DeviceCodeRequired);
    }
    let proof = sign(identity, &Zeroizing::new(poll_message(code)));
    #[derive(serde::Serialize)]
    struct PollBody<'a> {
        #[serde(rename = "deviceCode")]
        device_code: &'a str,
        proof: &'a str,
    }
    let body = to_zeroizing_json(&PollBody {
        device_code: code,
        proof: &proof,
    });
    let resp = post_json(&client, "/v1/device/token", body, timeout, policy).await?;
    match resp.status {
        200 => {}
        428 => return Ok(DevicePoll::Pending { slow_down: false }),
        429 => return Ok(DevicePoll::Pending { slow_down: true }),
        410 => return Err(LoginServiceError::Expired),
        403 => return Err(LoginServiceError::Denied),
        409 => {
            return Err(LoginServiceError::Conflict(LoginConflict::parse(
                &resp.body,
            )));
        }
        s => return Err(LoginServiceError::Http(s)),
    }
    let token = parse_token(&resp.body, "token")?;
    mobile_sign_in(identity, &client, token, channel).map(DevicePoll::SignedIn)
}

/// Exchange a native Apple credential (POST `/v1/apple/signin`) with a proof bound to the phone's keys. Every failure,
/// and an answer whose account is not an Apple one, is the same opaque error: provider answers can carry credentials.
// discipline-allow: suppression-reason the exchange takes Go SignInWithApple's arguments plus the policy and channel
#[allow(clippy::too_many_arguments)]
pub async fn sign_in_with_apple(
    identity: &PenIdentity,
    login_url: &str,
    device_name: &str,
    identity_token: &str,
    authorization_code: &str,
    nonce: &str,
    timeout: Duration,
    policy: LoginPolicy,
    channel: ChannelTag,
) -> Result<MobileSignIn, LoginServiceError> {
    if identity_token.trim().is_empty() || nonce.trim().is_empty() {
        return Err(LoginServiceError::AppleInputRequired);
    }
    let (client, _) = login_client_url(login_url, policy)?;
    let name = slug_device_name_for_login(device_name);
    let proof = sign(
        identity,
        &apple_signin_message(
            identity.sign_pub(),
            identity.noise_pub(),
            &name,
            identity_token,
            nonce,
        ),
    );
    #[derive(serde::Serialize)]
    struct AppleBody<'a> {
        #[serde(rename = "signPub")]
        sign_pub: &'a str,
        #[serde(rename = "noisePub")]
        noise_pub: &'a str,
        name: &'a str,
        #[serde(rename = "identityToken")]
        identity_token: &'a str,
        proof: &'a str,
        nonce: &'a str,
        #[serde(rename = "authorizationCode", skip_serializing_if = "str::is_empty")]
        authorization_code: &'a str,
    }
    let body = to_zeroizing_json(&AppleBody {
        sign_pub: &identity.sign_pub_b64(),
        noise_pub: &identity.noise_pub_b64(),
        name: &name,
        identity_token,
        proof: &proof,
        nonce,
        authorization_code,
    });
    let resp = post_json(&client, "/v1/apple/signin", body, timeout, policy)
        .await
        .map_err(|_| LoginServiceError::AppleNotVerified)?;
    if resp.status != 200 {
        return Err(LoginServiceError::AppleNotVerified);
    }
    let token =
        parse_token(&resp.body, "apple/signin").map_err(|_| LoginServiceError::AppleNotVerified)?;
    if token.account.provider != PROVIDER_APPLE {
        return Err(LoginServiceError::AppleNotVerified);
    }
    mobile_sign_in(identity, &client, token, channel)
        .map_err(|_| LoginServiceError::AppleNotVerified)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AccountWire {
    #[serde(rename = "accountId")]
    account_id: String,
    sub: String,
    email: String,
    provider: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct LoginKeyWire {
    kid: String,
    #[serde(rename = "pub")]
    pub_b64: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct MemberWire {
    #[serde(rename = "nodeId")]
    node_id: String,
    #[serde(rename = "noisePub")]
    noise_pub: String,
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct MeshWire {
    #[serde(rename = "meshId")]
    mesh_id: String,
    members: Option<Vec<MemberWire>>,
}

/// The assertion's wire form: exactly `body` and `sig`, as a JSON object (Go decodes it strictly).
struct AssertionWire {
    body: SecretString,
    sig: SecretString,
}

impl<'de> Deserialize<'de> for AssertionWire {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = AssertionWire;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object with exactly body and sig")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut m: A,
            ) -> Result<AssertionWire, A::Error> {
                let (mut body, mut sig) = (None, None);
                while let Some(k) = m.next_key::<String>()? {
                    let slot = match k.as_str() {
                        "body" => &mut body,
                        "sig" => &mut sig,
                        _ => return Err(serde::de::Error::custom("unknown assertion member")),
                    };
                    if slot.is_some() {
                        return Err(serde::de::Error::custom("duplicate assertion member"));
                    }
                    *slot = Some(m.next_value::<SecretString>()?);
                }
                match (body, sig) {
                    (Some(body), Some(sig)) => Ok(AssertionWire { body, sig }),
                    _ => Err(serde::de::Error::custom("missing assertion member")),
                }
            }
        }
        d.deserialize_map(V)
    }
}

#[derive(Deserialize)]
struct TokenWire {
    assertion: Option<AssertionWire>,
    #[serde(default)]
    account: AccountWire,
    #[serde(default, rename = "loginKey")]
    login_key: LoginKeyWire,
    #[serde(default)]
    mesh: Option<MeshWire>,
    #[serde(default)]
    entitlement: Option<SecretString>,
}

struct Token {
    assertion: Assertion,
    account: AccountWire,
    login_key: LoginKey,
    mesh: Option<MeshWire>,
    entitlement: Zeroizing<String>,
}

fn parse_token(body: &[u8], what: &'static str) -> Result<Token, LoginServiceError> {
    if !json_object(body) {
        return Err(LoginServiceError::Malformed(what));
    }
    let wire: TokenWire =
        serde_json::from_slice(body).map_err(|_| LoginServiceError::Malformed(what))?;
    let a = wire.assertion.ok_or(LoginServiceError::Malformed(what))?;
    let assertion = Assertion::parse_b64(&a.body.0, &a.sig.0)
        .map_err(|_| LoginServiceError::Malformed(what))?;
    Ok(Token {
        assertion,
        account: wire.account,
        login_key: LoginKey {
            kid: wire.login_key.kid,
            pub_b64: wire.login_key.pub_b64,
        },
        mesh: wire.mesh,
        entitlement: wire.entitlement.unwrap_or_default().0,
    })
}

fn canonical(account_id: &str, sub: &str) -> String {
    if account_id.is_empty() {
        sub
    } else {
        account_id
    }
    .to_owned()
}

/// Go `mobileSignInResult`: verify the assertion and its binding, then shape the result.
fn mobile_sign_in(
    identity: &PenIdentity,
    client: &str,
    token: Token,
    channel: ChannelTag,
) -> Result<MobileSignIn, LoginServiceError> {
    let a = &token.assertion;
    a.verify(&token.login_key)
        .map_err(|_| LoginServiceError::AssertionInvalid)?;
    let account_canonical = canonical(&token.account.account_id, &token.account.sub);
    let acct_matches = a.claims.sub == token.account.sub
        || (!account_canonical.is_empty()
            && canonical(&a.claims.account_id, &a.claims.sub) == account_canonical);
    if !a.for_keys(identity.sign_pub(), identity.noise_pub())
        || a.claims.iss != client
        || !acct_matches
    {
        return Err(LoginServiceError::NotBound);
    }
    #[derive(serde::Serialize)]
    struct AssertionOut<'a> {
        body: &'a str,
        sig: &'a str,
    }
    let (body_b64, sig_b64) = (
        Zeroizing::new(encode_b64url(&a.body)),
        Zeroizing::new(encode_b64url(&a.sig)),
    );
    let assertion_json = to_zeroizing_json_string(&AssertionOut {
        body: &body_b64,
        sig: &sig_b64,
    });
    let relays = compiled_relays(channel);
    let (mesh_id, members) = match token.mesh {
        Some(m) => {
            let members = m
                .members
                .unwrap_or_default()
                .into_iter()
                .filter(|x| !x.node_id.is_empty() && !x.noise_pub.is_empty())
                .map(|x| {
                    let name = x.name.trim();
                    OfferedMember {
                        name: if name.is_empty() {
                            x.node_id.clone()
                        } else {
                            name.to_owned()
                        },
                        node_id: x.node_id,
                        noise_pub: x.noise_pub,
                        relays: relays.clone(),
                    }
                })
                .collect();
            (m.mesh_id, members)
        }
        None => (String::new(), Vec::new()),
    };
    let provider = token.account.provider.trim().to_lowercase();
    let provider = if provider == PROVIDER_GITHUB || provider == PROVIDER_APPLE {
        provider
    } else {
        PROVIDER_GOOGLE.to_owned()
    };
    Ok(MobileSignIn {
        account_id: account_canonical,
        sub: token.account.sub,
        email: token.account.email,
        provider,
        assertion_json,
        entitlement: Zeroizing::new(token.entitlement.trim().to_owned()),
        mesh_id,
        members,
    })
}

#[cfg(test)]
pub(crate) mod tests;
