//! The FCM provider (`push_fcm.go`): the HTTP v1 send API, authenticated with OAuth2 access tokens the provider mints
//! itself from a Google service account (an RS256 JWT bearer grant). It never trusts URLs found in the credentials
//! file: the token endpoint and the send API are Google's unless the configuration names others.
//!
//! Access tokens are cached until five minutes before they expire (a short-lived one for half its life, a gateway's
//! lifetime capped at 24 hours), fetched by one sender at a time while the others wait for it, and dropped and
//! fetched once more when FCM answers 401. Only FCM's structured `UNREGISTERED` code means the token is gone; a bare
//! 404 (a wrong project or endpoint) must not prune every registration.
//!
//! Error texts are Go's and name the HTTP status and the FCM or OAuth error code only.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use futures_util::future::BoxFuture;
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use rustls_pki_types::pem::SectionKind;
use serde::Serialize;
use serde_json::Value;
use zeroize::Zeroizing;

use super::jwt::client::Protocols;
use super::jwt::der::{Pkcs8Key, classify_pkcs8, rsa_modulus_bits};
use super::jwt::{
    Delivery, PushConfigError, PushHttpClient, b64url, base_url, dismiss_collapse_id,
    first_pem_block, go_field, go_json, go_object, go_string_field, jwt_segment, read_bounded_file,
    request_error, safe_code, ttl_seconds, unix_seconds, unix_seconds_after, validate_message,
};
use super::provider::{
    PUSH_KIND_DISMISS, PUSH_KIND_NEEDS_YOU, PUSH_KIND_TURN_COMPLETED, PUSH_KIND_TURN_FAILED,
    PushMessage, PushOutcome, PushProvider, PushProviderError, PushTarget,
};
use crate::clock::{Clock, SystemClock};
use crate::extensions::push::sealed::SealedEnvelope;

#[cfg(test)]
mod tests;

/// `fcmDefaultTokenURL`.
pub const FCM_DEFAULT_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// `fcmDefaultSendURL`.
pub const FCM_DEFAULT_SEND_URL: &str = "https://fcm.googleapis.com";
/// `fcmScope`.
pub const FCM_SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
/// `fcmMaxCredentialsFile`: a service account JSON file is at most 64 KiB (a real one is about 2.3 KiB).
pub const FCM_MAX_CREDENTIALS_FILE: usize = 64 << 10;
/// `fcmAssertionLifetime`: the JWT assertion's exp - iat (Google's maximum).
pub const FCM_ASSERTION_LIFETIME: Duration = Duration::from_secs(3600);
/// `fcmTokenEarlyRefresh`: a cached access token is replaced this long before it expires.
pub const FCM_TOKEN_EARLY_REFRESH: Duration = Duration::from_secs(5 * 60);
/// `fcmMaxTokenLifetime`: caps a gateway's `expires_in`.
pub const FCM_MAX_TOKEN_LIFETIME: Duration = Duration::from_secs(24 * 3600);
/// `fcmMaxAccessToken`: bounds an access token taken from the token endpoint.
pub const FCM_MAX_ACCESS_TOKEN: usize = 4096;
/// `fcmMaxDeviceToken`: bounds an FCM registration token.
pub const FCM_MAX_DEVICE_TOKEN: usize = 4096;
/// `fcmMaxTTL`: FCM's limit for `android.ttl` (28 days).
pub const FCM_MAX_TTL: Duration = Duration::from_secs(28 * 24 * 3600);

/// Configures an [`FcmProvider`] (Go's `FCMConfig`).
#[derive(Clone, Default)]
pub struct FcmConfig {
    /// A Google service account key file ([`load_fcm_credentials_file`]). Zeroed when dropped.
    pub credentials_json: Zeroizing<Vec<u8>>,
    /// Overrides the credentials' `project_id` when set.
    pub project_id: String,
    /// The OAuth2 token endpoint; empty means Google's. The credentials file's `token_uri` is never used.
    pub token_url: String,
    /// The FCM API base; empty means `https://fcm.googleapis.com`.
    pub send_url: String,
    /// The HTTPS client; `None` builds a dedicated one with Mozilla's roots (Go's nil `HTTPClient`).
    pub http_client: Option<PushHttpClient>,
    /// The wall clock behind assertion times and token expiry; `None` is the system clock.
    pub clock: Option<Arc<dyn Clock>>,
}

impl fmt::Debug for FcmConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FcmConfig")
            .field(
                "credentials_json",
                &format_args!("<{} bytes, redacted>", self.credentials_json.len()),
            )
            .field("project_id", &self.project_id)
            .field("token_url", &self.token_url)
            .field("send_url", &self.send_url)
            .field("http_client", &self.http_client)
            .finish_non_exhaustive()
    }
}

/// `LoadFCMCredentialsFile`: reads a service account JSON file of at most 64 KiB. Errors name the path, never the
/// contents.
pub fn load_fcm_credentials_file(
    path: impl AsRef<Path>,
) -> Result<Zeroizing<Vec<u8>>, PushConfigError> {
    read_bounded_file(path.as_ref(), FCM_MAX_CREDENTIALS_FILE)
}

/// Delivers to Android devices through FCM HTTP v1 (Go's `FCMProvider`). Safe for concurrent use.
pub struct FcmProvider {
    key: RsaKeyPair,
    rng: SystemRandom,
    key_id: String,
    client_email: String,
    token_url: String,
    send_url: String,
    client: PushHttpClient,
    clock: Arc<dyn Clock>,
    /// Admits one token request at a time; waiters give up when their send is dropped (Go's `fetching`).
    fetching: tokio::sync::Mutex<()>,
    /// The cached access token and when it stops being used.
    token: Mutex<Option<(String, SystemTime)>>,
}

impl fmt::Debug for FcmProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FcmProvider")
            .field("token_url", &self.token_url)
            .field("send_url", &self.send_url)
            .finish_non_exhaustive()
    }
}

/// The service account fields Go reads (`push_fcm.go:89-95`).
struct Credentials {
    kind: String,
    project_id: String,
    private_key_id: String,
    private_key: Zeroizing<String>,
    client_email: String,
}

/// Go's `json.Unmarshal` of the credentials into that struct: an object (or `null`), field names matched
/// ignoring case, other fields ignored, a non-string value in one of the five refused.
fn parse_credentials(raw: &[u8]) -> Result<Credentials, ()> {
    let object = go_object(raw)?;
    Ok(Credentials {
        kind: go_string_field(&object, "type")?,
        project_id: go_string_field(&object, "project_id")?,
        private_key_id: go_string_field(&object, "private_key_id")?,
        private_key: Zeroizing::new(go_string_field(&object, "private_key")?),
        client_email: go_string_field(&object, "client_email")?,
    })
}

impl FcmProvider {
    /// `NewFCMProvider`: validates `c` and parses the service account, in Go's order.
    pub fn new(c: FcmConfig) -> Result<FcmProvider, PushConfigError> {
        if c.credentials_json.is_empty() || c.credentials_json.len() > FCM_MAX_CREDENTIALS_FILE {
            return Err(PushConfigError::new(
                "fcm: credentials JSON is empty or larger than 64 KiB",
            ));
        }
        let creds = parse_credentials(&c.credentials_json).map_err(|()| {
            PushConfigError::new("fcm: credentials are not a valid service account JSON object")
        })?;
        if creds.kind != "service_account" {
            return Err(PushConfigError::new(
                "fcm: credentials type must be service_account",
            ));
        }
        if !valid_email(&creds.client_email) {
            return Err(PushConfigError::new(
                "fcm: credentials client_email is missing or invalid",
            ));
        }
        let key = parse_key(&creds.private_key)?;
        let project = if c.project_id.is_empty() {
            creds.project_id.as_str()
        } else {
            c.project_id.as_str()
        };
        if !valid_project_id(project) {
            return Err(PushConfigError::new(
                "fcm: project id must be 1-63 characters of a-z, 0-9 and '-'",
            ));
        }
        let token_url = base_url("fcm: token URL", &c.token_url, FCM_DEFAULT_TOKEN_URL)?;
        let send_base = base_url("fcm: send URL", &c.send_url, FCM_DEFAULT_SEND_URL)?;
        // private_key_id becomes the assertion's kid only when it looks like one (40 hex today).
        let key_id = if creds.private_key_id.len() > 128 || !alnum(&creds.private_key_id) {
            String::new()
        } else {
            creds.private_key_id.clone()
        };
        Ok(FcmProvider {
            key,
            rng: SystemRandom::new(),
            key_id,
            client_email: creds.client_email.clone(),
            token_url,
            // The project id is [a-z0-9-] only, so Go's url.PathEscape leaves it as is.
            send_url: format!("{send_base}/v1/projects/{project}/messages:send"),
            client: c.http_client.unwrap_or_else(PushHttpClient::new),
            clock: c.clock.unwrap_or_else(|| Arc::new(SystemClock)),
            fetching: tokio::sync::Mutex::new(()),
            token: Mutex::new(None),
        })
    }

    /// The OAuth2 token endpoint in use.
    pub fn token_url(&self) -> &str {
        &self.token_url
    }

    /// The full send URL in use (`<base>/v1/projects/<project>/messages:send`).
    pub fn send_url(&self) -> &str {
        &self.send_url
    }

    /// `cachedToken`.
    fn cached_token(&self) -> Option<String> {
        let cached = self.token.lock().unwrap_or_else(|p| p.into_inner());
        match cached.as_ref() {
            Some((tok, until)) if self.clock.now() < *until => Some(tok.clone()),
            _ => None,
        }
    }

    /// `invalidate`: drops the cached token if it is still the one the gateway rejected.
    fn invalidate(&self, rejected: &str) {
        let mut cached = self.token.lock().unwrap_or_else(|p| p.into_inner());
        if cached.as_ref().is_some_and(|(tok, _)| tok == rejected) {
            *cached = None;
        }
    }

    /// `accessToken`: the cached access token, or one fetched now; concurrent callers share one fetch.
    async fn access_token(&self) -> Result<String, PushProviderError> {
        if let Some(tok) = self.cached_token() {
            return Ok(tok);
        }
        let _fetching = self.fetching.lock().await;
        if let Some(tok) = self.cached_token() {
            return Ok(tok);
        }
        let (tok, lifetime) = self.fetch_token().await?;
        let until = self.clock.now().checked_add(lifetime);
        let mut cached = self.token.lock().unwrap_or_else(|p| p.into_inner());
        *cached = until.map(|until| (tok.clone(), until));
        Ok(tok)
    }

    /// `assertion`: the RS256 JWT of the bearer grant.
    fn assertion(&self, now: SystemTime) -> Result<String, PushProviderError> {
        #[derive(Serialize)]
        struct Header<'a> {
            alg: &'a str,
            typ: &'a str,
            #[serde(skip_serializing_if = "str::is_empty")]
            kid: &'a str,
        }
        #[derive(Serialize)]
        struct Claims<'a> {
            iss: &'a str,
            scope: &'a str,
            aud: &'a str,
            iat: i64,
            exp: i64,
        }
        let failed = || PushProviderError("fcm: signing oauth assertion failed".into());
        let header = jwt_segment(&Header {
            alg: "RS256",
            typ: "JWT",
            kid: &self.key_id,
        })
        .map_err(|_| failed())?;
        let claims = jwt_segment(&Claims {
            iss: &self.client_email,
            scope: FCM_SCOPE,
            aud: &self.token_url,
            iat: unix_seconds(now),
            exp: unix_seconds_after(now, FCM_ASSERTION_LIFETIME),
        })
        .map_err(|_| failed())?;
        let signing_input = format!("{header}.{claims}");
        let mut sig = vec![0u8; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &self.rng,
                signing_input.as_bytes(),
                &mut sig,
            )
            .map_err(|_| failed())?;
        Ok(format!("{signing_input}.{}", b64url(&sig)))
    }

    /// `fetchToken`: runs the JWT bearer grant; returns the access token and how long to cache it.
    async fn fetch_token(&self) -> Result<(String, Duration), PushProviderError> {
        let assertion = self.assertion(self.clock.now())?;
        // url.Values.Encode: keys sorted, query-escaped.
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("assertion", &assertion)
            .append_pair("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer")
            .finish();
        let resp = self
            .client
            .post(
                Protocols::Http2OrHttp1,
                &self.token_url,
                &[("content-type", "application/x-www-form-urlencoded")],
                form.into_bytes(),
            )
            .await
            .map_err(|e| request_error("fcm: oauth", &e, &[&assertion]))?;
        let oauth = |text: &str| PushProviderError(format!("fcm: oauth: {text}"));
        if resp.status != 200 {
            let error = go_object(&resp.body)
                .and_then(|o| go_string_field(&o, "error"))
                .unwrap_or_default();
            return Err(oauth(&format!(
                "status {} {}",
                resp.status,
                safe_code(&error)
            )));
        }
        let answer = parse_token_answer(&resp.body)
            .map_err(|()| oauth("token response is not valid JSON"))?;
        if !answer.token_type.eq_ignore_ascii_case("bearer") {
            return Err(oauth("token type is not bearer"));
        }
        if answer.access_token.len() > FCM_MAX_ACCESS_TOKEN
            || !valid_device_token(&answer.access_token)
        {
            return Err(oauth("access token is missing or malformed"));
        }
        if answer.expires_in <= 0 {
            return Err(oauth("expires_in is not positive"));
        }
        let life =
            Duration::from_secs(answer.expires_in.unsigned_abs()).min(FCM_MAX_TOKEN_LIFETIME);
        // Refresh 5 minutes early; a short-lived token is kept for half its life instead.
        let cache = life.saturating_sub(FCM_TOKEN_EARLY_REFRESH).max(life / 2);
        Ok((answer.access_token, cache))
    }

    /// Go's `Send` with its `(PushOutcome, error)`: posts one notification. Dropping the future cancels the request
    /// (and a token fetch it is running).
    pub async fn deliver(&self, target: &PushTarget, message: &PushMessage) -> Delivery {
        let m = message;
        if !valid_device_token(&target.token) {
            return Delivery::gone("fcm: registration token is empty, too long or malformed");
        }
        if let Err(e) = validate_message(m) {
            return Delivery::failed(format!("fcm: {e}"));
        }
        let body = match send_body(&target.token, m) {
            Ok(body) => body,
            Err(()) => return Delivery::failed("fcm: encoding message failed"),
        };
        let mut attempt = 0;
        loop {
            let access = match self.access_token().await {
                Ok(access) => access,
                Err(e) => return Delivery::Failed(e),
            };
            let authorization = format!("Bearer {access}");
            let resp = match self
                .client
                .post(
                    Protocols::Http2OrHttp1,
                    &self.send_url,
                    &[
                        ("authorization", &authorization),
                        ("content-type", "application/json; charset=utf-8"),
                    ],
                    body.clone(),
                )
                .await
            {
                Ok(resp) => resp,
                Err(e) => {
                    return Delivery::Failed(request_error("fcm", &e, &[&target.token, &access]));
                }
            };
            if resp.status == 200 {
                return Delivery::Delivered;
            }
            let code = error_code(&resp.body);
            if code == "UNREGISTERED" {
                return Delivery::gone(format!("fcm: status {} {code}", resp.status));
            }
            if resp.status == 401 && attempt == 0 {
                self.invalidate(&access);
                attempt += 1;
                continue;
            }
            return Delivery::failed(format!("fcm: status {} {code}", resp.status));
        }
    }
}

impl PushProvider for FcmProvider {
    /// [`FcmProvider::deliver`] in the trait's form ([`Delivery::into_result`]).
    fn send<'a>(
        &'a self,
        target: &'a PushTarget,
        message: &'a PushMessage,
    ) -> BoxFuture<'a, Result<PushOutcome, PushProviderError>> {
        Box::pin(async move { self.deliver(target, message).await.into_result() })
    }
}

/// The token endpoint's answer as Go's `json.Unmarshal` reads it into `{access_token string; expires_in int64;
/// token_type string}`: a mistyped field, a fraction or an out-of-range `expires_in` fails the whole answer.
struct TokenAnswer {
    access_token: String,
    expires_in: i64,
    token_type: String,
}

fn parse_token_answer(raw: &[u8]) -> Result<TokenAnswer, ()> {
    let object = go_object(raw)?;
    let expires_in = match go_field(&object, "expires_in") {
        None | Some(Value::Null) => 0,
        Some(Value::Number(n)) => n.as_i64().ok_or(())?,
        Some(_) => return Err(()),
    };
    Ok(TokenAnswer {
        access_token: go_string_field(&object, "access_token")?,
        expires_in,
        token_type: go_string_field(&object, "token_type")?,
    })
}

/// `fcmErrorCode`: the FcmError `errorCode` of an error answer, else the google.rpc status, else `unknown`; a
/// body Go's `json.Unmarshal` would refuse (invalid JSON, a mistyped field) is `unknown`.
fn error_code(raw: &[u8]) -> String {
    fn read(raw: &[u8]) -> Result<(Vec<String>, String), ()> {
        let object = go_object(raw)?;
        let error = match go_field(&object, "error") {
            None | Some(Value::Null) => return Ok((Vec::new(), String::new())),
            Some(Value::Object(e)) => e,
            Some(_) => return Err(()),
        };
        let status = go_string_field(error, "status")?;
        let mut codes = Vec::new();
        match go_field(error, "details") {
            None | Some(Value::Null) => {}
            Some(Value::Array(details)) => {
                for d in details {
                    match d {
                        Value::Null => codes.push(String::new()),
                        Value::Object(d) => codes.push(go_string_field(d, "errorCode")?),
                        _ => return Err(()),
                    }
                }
            }
            Some(_) => return Err(()),
        }
        Ok((codes, status))
    }
    match read(raw) {
        Err(()) => "unknown".to_string(),
        Ok((codes, status)) => match codes.iter().find(|c| !c.is_empty()) {
            Some(code) => safe_code(code).to_string(),
            None => safe_code(&status).to_string(),
        },
    }
}

/// `fcmChannel`: the Android notification channel the app creates for a kind.
fn channel(kind: &str) -> &'static str {
    match kind {
        PUSH_KIND_NEEDS_YOU => "needs_you",
        PUSH_KIND_TURN_COMPLETED | PUSH_KIND_TURN_FAILED => "turn_updates",
        _ => "bot_replies",
    }
}

#[derive(Serialize)]
struct Notification<'a> {
    title: &'a str,
    body: &'a str,
}

#[derive(Serialize)]
struct AndroidNotification<'a> {
    channel_id: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    tag: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    notification_count: Option<i64>,
}

#[derive(Serialize)]
struct Android<'a> {
    priority: &'a str,
    ttl: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    collapse_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    notification: Option<AndroidNotification<'a>>,
}

#[derive(Serialize)]
struct Message<'a> {
    token: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    notification: Option<Notification<'a>>,
    data: BTreeMap<&'a str, String>,
    android: Android<'a>,
}

#[derive(Serialize)]
struct SendBody<'a> {
    message: Message<'a>,
}

/// `fcmSealedBody`: data-only, so the app's messaging service always runs and nothing shows before it opened the
/// envelope. A clear shares its alert's collapse key, so it replaces one that was not delivered yet.
fn sealed_send_body(token: &str, m: &PushMessage, e: &SealedEnvelope) -> Result<Vec<u8>, ()> {
    let data = BTreeMap::from([
        ("goat_seal_v", e.v.to_string()),
        ("goat_seal_kid", e.kid.clone()),
        ("goat_seal_ep", e.ep.to_string()),
        ("goat_seal_seq", e.seq.to_string()),
        ("goat_seal_op", e.op.clone()),
        ("goat_seal_c", e.collapse_token.clone()),
        ("goat_seal_ct", e.ct.clone()),
    ]);
    let message = Message {
        token,
        notification: None,
        data,
        android: Android {
            priority: if e.is_clear() { "NORMAL" } else { "HIGH" },
            ttl: format!("{}s", ttl_seconds(m.ttl.min(FCM_MAX_TTL))),
            collapse_key: e.collapse_token.clone(),
            notification: None,
        },
    };
    go_json(&SendBody { message }).map_err(|_| ())
}

/// The send body (`push_fcm.go:404-449`). FCM collapses notification messages by default, so each needs_you gets
/// its own collapse key and tray tag (its event id): one approval never replaces another (stored offline, FCM keeps
/// at most 4 distinct collapse keys per device; the app re-syncs pending approvals when it opens). A dismiss is
/// data-only: nothing shows; the app syncs its badge and clears the thread's notifications.
fn send_body(token: &str, m: &PushMessage) -> Result<Vec<u8>, ()> {
    if let Some(e) = &m.sealed {
        return sealed_send_body(token, m, e);
    }
    let (collapse, tag) = if m.kind == PUSH_KIND_NEEDS_YOU {
        (m.event_id.as_str(), m.event_id.as_str())
    } else {
        (m.collapse_id.as_str(), m.collapse_id.as_str())
    };
    let ttl = m.ttl.min(FCM_MAX_TTL);
    let mut data = BTreeMap::new();
    data.insert("v", "1".to_string());
    data.insert("kind", m.kind.clone());
    data.insert("eventId", m.event_id.clone());
    if !m.thread_id.is_empty() {
        data.insert("threadId", m.thread_id.clone());
    }
    if !m.bot_id.is_empty() {
        data.insert("botId", m.bot_id.clone());
    }
    if !m.environment_id.is_empty() {
        data.insert("environmentId", m.environment_id.clone());
    }
    let mut msg = Message {
        token,
        notification: Some(Notification {
            title: &m.title,
            body: &m.body,
        }),
        data,
        android: Android {
            priority: "HIGH",
            ttl: format!("{}s", ttl_seconds(ttl)),
            collapse_key: collapse.to_string(),
            notification: Some(AndroidNotification {
                channel_id: channel(&m.kind),
                tag,
                notification_count: m.badge,
            }),
        },
    };
    if m.kind == PUSH_KIND_DISMISS {
        msg.notification = None;
        msg.android.notification = None;
        msg.android.priority = "NORMAL";
        msg.android.collapse_key = dismiss_collapse_id(&m.thread_id);
        if let Some(badge) = m.badge {
            msg.data.insert("badge", badge.to_string());
        }
    }
    go_json(&SendBody { message: msg }).map_err(|_| ())
}

/// `fcmParseKey` with Go's texts: PKCS#8 (`PRIVATE KEY`) or PKCS#1 (`RSA PRIVATE KEY`), RSA, at least 2048
/// bits. ring signs RS256 with keys of 2048 to 8192 bits and a public exponent of at least 65537 (Google's are
/// 2048-bit, e = 65537); a larger or otherwise unusual key Go would take is refused as not valid.
fn parse_key(key_pem: &str) -> Result<RsaKeyPair, PushConfigError> {
    let Some((kind, der)) = first_pem_block(key_pem.as_bytes()) else {
        return Err(PushConfigError::new(
            "fcm: credentials private_key is not PEM",
        ));
    };
    let too_small =
        || PushConfigError::new("fcm: credentials private_key must be at least 2048 bits");
    match kind {
        SectionKind::PrivateKey => {
            let not_valid =
                || PushConfigError::new("fcm: credentials private_key is not valid PKCS#8");
            match classify_pkcs8(&der) {
                None => Err(not_valid()),
                Some(Pkcs8Key::Rsa { bits }) if bits < 2048 => Err(too_small()),
                Some(Pkcs8Key::Rsa { .. }) => RsaKeyPair::from_pkcs8(&der).map_err(|_| not_valid()),
                Some(Pkcs8Key::EcP256 { .. } | Pkcs8Key::OtherSupported) => Err(
                    PushConfigError::new("fcm: credentials private_key must be an RSA key"),
                ),
            }
        }
        SectionKind::RsaPrivateKey => {
            let not_valid =
                || PushConfigError::new("fcm: credentials private_key is not valid PKCS#1");
            match rsa_modulus_bits(&der) {
                None => Err(not_valid()),
                Some(bits) if bits < 2048 => Err(too_small()),
                Some(_) => RsaKeyPair::from_der(&der).map_err(|_| not_valid()),
            }
        }
        _ => Err(PushConfigError::new(
            "fcm: credentials private_key must be a PEM PRIVATE KEY",
        )),
    }
}

/// `fcmAlnum`: non-empty ASCII letters and digits.
fn alnum(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric())
}

/// `fcmValidEmail`: 3-320 printable ASCII characters without spaces, exactly one '@', not first or last.
fn valid_email(s: &str) -> bool {
    let b = s.as_bytes();
    (3..=320).contains(&b.len())
        && b.iter().filter(|&&c| c == b'@').count() == 1
        && b[0] != b'@'
        && b[b.len() - 1] != b'@'
        && b.iter().all(|&c| c > b' ' && c < 0x7f)
}

/// `fcmValidProjectID`: 1-63 characters of a-z, 0-9 and '-'.
fn valid_project_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// `fcmValidDeviceToken`: 1-4096 printable ASCII characters without spaces; anything else can never be valid. Also
/// the shape an access token must have.
fn valid_device_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= FCM_MAX_DEVICE_TOKEN && s.bytes().all(|c| c > b' ' && c < 0x7f)
}
