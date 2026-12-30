//! APNs over HTTP/2 (`push_apns.go`). Select the device's gateway and renew rejected ES256 tokens once. Treat
//! 410 and 400 `BadDeviceToken` or `Unregistered` as gone. Errors expose only status and APNs reason.

use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use futures_util::future::BoxFuture;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use rustls_pki_types::pem::SectionKind;
use serde::Serialize;
use zeroize::Zeroizing;

use super::jwt::client::Protocols;
use super::jwt::der::{Pkcs8Key, classify_pkcs8};
use super::jwt::{
    Delivery, PushConfigError, PushHttpClient, b64url, base_url, first_pem_block, go_json,
    go_object, go_string_field, jwt_segment, read_bounded_file, request_error, safe_code,
    unix_seconds, unix_seconds_after, validate_message,
};
use super::provider::{
    PUSH_ENV_SANDBOX, PUSH_KIND_DISMISS, PUSH_KIND_NEEDS_YOU, PushMessage, PushOutcome,
    PushProvider, PushProviderError, PushTarget,
};
use crate::clock::{Clock, SystemClock};
use crate::extensions::push::sealed::{PUSH_SEALED_BODY, PUSH_SEALED_TITLE, SealedEnvelope};

#[cfg(test)]
pub(crate) mod tests;

/// `apnsDefaultProductionURL`.
pub const APNS_DEFAULT_PRODUCTION_URL: &str = "https://api.push.apple.com";
/// `apnsDefaultSandboxURL`.
pub const APNS_DEFAULT_SANDBOX_URL: &str = "https://api.sandbox.push.apple.com";
/// Reuse for 45 minutes to stay between Apple's 20-minute refresh floor and one-hour expiry.
pub const APNS_JWT_MAX_AGE: Duration = Duration::from_secs(45 * 60);
/// `apnsMaxKeyFile`: a .p8 key file is at most 16 KiB (a real one is about 250 bytes).
pub const APNS_MAX_KEY_FILE: usize = 16 << 10;
/// `apnsMaxToken`: a hex device token is at most 200 characters (Apple's are 64 today).
pub const APNS_MAX_TOKEN: usize = 200;
/// `apnsMaxPayload`: APNs' limit for a regular remote notification.
pub const APNS_MAX_PAYLOAD: usize = 4096;

/// Configures an [`ApnsProvider`] (Go's `APNsConfig`).
#[derive(Clone, Default)]
pub struct ApnsConfig {
    /// Apple .p8 P-256 PKCS#8 PEM including the public key, zeroed on drop ([`load_apns_key_file`]).
    pub key_pem: Zeroizing<Vec<u8>>,
    /// The key's id and the developer team id (10 alphanumerics from Apple).
    pub key_id: String,
    pub team_id: String,
    /// The app's bundle id (`apns-topic`).
    pub topic: String,
    /// Empty means Apple's gateways.
    pub production_url: String,
    pub sandbox_url: String,
    /// The HTTPS client; `None` builds a dedicated one with Mozilla's roots (Go's nil `HTTPClient`).
    pub http_client: Option<PushHttpClient>,
    /// The wall clock behind provider token ages and `apns-expiration`; `None` is the system clock.
    pub clock: Option<Arc<dyn Clock>>,
}

impl fmt::Debug for ApnsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApnsConfig")
            .field(
                "key_pem",
                &format_args!("<{} bytes, redacted>", self.key_pem.len()),
            )
            .field("key_id", &self.key_id)
            .field("team_id", &self.team_id)
            .field("topic", &self.topic)
            .field("production_url", &self.production_url)
            .field("sandbox_url", &self.sandbox_url)
            .field("http_client", &self.http_client)
            .finish_non_exhaustive()
    }
}

/// `LoadAPNsKeyFile`: reads a .p8 signing key file of at most 16 KiB. Errors name the path, never the contents.
pub fn load_apns_key_file(path: impl AsRef<Path>) -> Result<Zeroizing<Vec<u8>>, PushConfigError> {
    read_bounded_file(path.as_ref(), APNS_MAX_KEY_FILE)
}

/// Delivers to iOS devices through APNs (Go's `APNsProvider`). Safe for concurrent use.
pub struct ApnsProvider {
    key: EcdsaKeyPair,
    rng: SystemRandom,
    key_id: String,
    team_id: String,
    topic: String,
    production_url: String,
    sandbox_url: String,
    client: PushHttpClient,
    clock: Arc<dyn Clock>,
    /// The cached provider token and when it was signed.
    jwt: Mutex<Option<(String, SystemTime)>>,
}

impl fmt::Debug for ApnsProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApnsProvider")
            .field("key_id", &self.key_id)
            .field("team_id", &self.team_id)
            .field("topic", &self.topic)
            .field("production_url", &self.production_url)
            .field("sandbox_url", &self.sandbox_url)
            .finish_non_exhaustive()
    }
}

impl ApnsProvider {
    /// `NewAPNsProvider`: validates `c` (ids, topic, key, gateway URLs, in Go's order) and parses its key.
    pub fn new(c: ApnsConfig) -> Result<ApnsProvider, PushConfigError> {
        if !valid_id(&c.key_id) {
            return Err(PushConfigError::new(
                "apns: key id must be 1-64 ASCII letters or digits",
            ));
        }
        if !valid_id(&c.team_id) {
            return Err(PushConfigError::new(
                "apns: team id must be 1-64 ASCII letters or digits",
            ));
        }
        if !valid_topic(&c.topic) {
            return Err(PushConfigError::new(
                "apns: topic must be 1-255 printable ASCII characters without spaces",
            ));
        }
        let rng = SystemRandom::new();
        let key = parse_key(&c.key_pem, &rng)?;
        let production_url = base_url(
            "apns: production URL",
            &c.production_url,
            APNS_DEFAULT_PRODUCTION_URL,
        )?;
        let sandbox_url = base_url(
            "apns: sandbox URL",
            &c.sandbox_url,
            APNS_DEFAULT_SANDBOX_URL,
        )?;
        Ok(ApnsProvider {
            key,
            rng,
            key_id: c.key_id,
            team_id: c.team_id,
            topic: c.topic,
            production_url,
            sandbox_url,
            client: c.http_client.unwrap_or_else(PushHttpClient::new),
            clock: c.clock.unwrap_or_else(|| Arc::new(SystemClock)),
            jwt: Mutex::new(None),
        })
    }

    /// The production gateway base URL in use.
    pub fn production_url(&self) -> &str {
        &self.production_url
    }

    /// The sandbox gateway base URL in use.
    pub fn sandbox_url(&self) -> &str {
        &self.sandbox_url
    }

    /// Reuse ES256 tokens younger than 45 minutes, including across clock rollback.
    pub(crate) fn provider_token(&self) -> Result<String, PushProviderError> {
        let mut cached = self.jwt.lock().unwrap_or_else(|p| p.into_inner());
        let now = self.clock.now();
        if let Some((tok, issued)) = cached.as_ref() {
            let age = now.duration_since(*issued).unwrap_or(Duration::ZERO);
            if age < APNS_JWT_MAX_AGE {
                return Ok(tok.clone());
            }
        }
        let tok = self.sign_jwt(now)?;
        *cached = Some((tok.clone(), now));
        Ok(tok)
    }

    /// Invalidate only the rejected token so concurrent failures trigger a single replacement.
    pub(crate) fn invalidate(&self, rejected: &str) {
        let mut cached = self.jwt.lock().unwrap_or_else(|p| p.into_inner());
        if cached.as_ref().is_some_and(|(tok, _)| tok == rejected) {
            *cached = None;
        }
    }

    fn sign_jwt(&self, now: SystemTime) -> Result<String, PushProviderError> {
        #[derive(Serialize)]
        struct Header<'a> {
            alg: &'a str,
            kid: &'a str,
        }
        #[derive(Serialize)]
        struct Claims<'a> {
            iss: &'a str,
            iat: i64,
        }
        let failed = || PushProviderError("apns: signing provider token failed".into());
        let header = jwt_segment(&Header {
            alg: "ES256",
            kid: &self.key_id,
        })
        .map_err(|_| failed())?;
        let claims = jwt_segment(&Claims {
            iss: &self.team_id,
            iat: unix_seconds(now),
        })
        .map_err(|_| failed())?;
        let signing_input = format!("{header}.{claims}");
        // ECDSA_P256_SHA256_FIXED_SIGNING hashes with SHA-256 and gives r || s, 32 bytes each (JWS ES256).
        let sig = self
            .key
            .sign(&self.rng, signing_input.as_bytes())
            .map_err(|_| failed())?;
        Ok(format!("{signing_input}.{}", b64url(sig.as_ref())))
    }

    /// Go's `Send` with its `(PushOutcome, error)`: posts one notification. Dropping the future cancels the request.
    pub async fn deliver(&self, target: &PushTarget, message: &PushMessage) -> Delivery {
        let m = message;
        if !valid_token(&target.token) {
            return Delivery::gone("apns: device token is not 1-200 hex characters");
        }
        if let Err(e) = validate_message(m) {
            return Delivery::failed(format!("apns: {e}"));
        }
        let body = match payload(m) {
            Ok(body) => body,
            Err(()) => return Delivery::failed("apns: encoding payload failed"),
        };
        if body.len() > APNS_MAX_PAYLOAD {
            return Delivery::failed("apns: payload larger than 4096 bytes");
        }
        let base = if target.environment == PUSH_ENV_SANDBOX {
            &self.sandbox_url
        } else {
            &self.production_url
        };
        let endpoint = format!("{base}/3/device/{}", target.token);
        let dismiss = m.sealed.is_none() && m.kind == PUSH_KIND_DISMISS;
        let clear = m.sealed.as_ref().is_some_and(SealedEnvelope::is_clear);

        let mut attempt = 0;
        loop {
            let jwt = match self.provider_token() {
                Ok(jwt) => jwt,
                Err(e) => return Delivery::Failed(e),
            };
            let authorization = format!("bearer {jwt}");
            let expiration;
            let mut headers: Vec<(&'static str, &str)> = vec![
                ("authorization", &authorization),
                ("apns-topic", &self.topic),
                ("apns-push-type", "alert"),
            ];
            if dismiss {
                // Low priority, delivered now or never (expiration 0), one badge slot per device.
                headers.push(("apns-priority", "5"));
                headers.push(("apns-expiration", "0"));
                headers.push(("apns-collapse-id", "goat-badge"));
            } else {
                expiration = unix_seconds_after(self.clock.now(), m.ttl).to_string();
                headers.push(("apns-priority", if clear { "5" } else { "10" }));
                headers.push(("apns-expiration", &expiration));
                if !m.collapse_id.is_empty() {
                    headers.push(("apns-collapse-id", &m.collapse_id));
                }
            }
            headers.push(("content-type", "application/json"));

            let resp = match self
                .client
                .post(Protocols::Http2Only, &endpoint, &headers, body.clone())
                .await
            {
                Ok(resp) => resp,
                Err(e) => {
                    return Delivery::Failed(request_error("apns", &e, &[&target.token, &jwt]));
                }
            };
            if resp.status == 200 {
                return Delivery::Delivered;
            }
            let reason = go_object(&resp.body)
                .and_then(|o| go_string_field(&o, "reason"))
                .unwrap_or_default();
            let reason = safe_code(&reason);
            match resp.status {
                410 => return Delivery::gone(format!("apns: status 410 {reason}")),
                400 if reason == "BadDeviceToken" || reason == "Unregistered" => {
                    return Delivery::gone(format!("apns: status 400 {reason}"));
                }
                403 if attempt == 0
                    && (reason == "ExpiredProviderToken" || reason == "InvalidProviderToken") =>
                {
                    self.invalidate(&jwt);
                    attempt += 1;
                    continue;
                }
                status => return Delivery::failed(format!("apns: status {status} {reason}")),
            }
        }
    }
}

impl PushProvider for ApnsProvider {
    /// [`ApnsProvider::deliver`] in the trait's form ([`Delivery::into_result`]).
    fn send<'a>(
        &'a self,
        target: &'a PushTarget,
        message: &'a PushMessage,
    ) -> BoxFuture<'a, Result<PushOutcome, PushProviderError>> {
        Box::pin(async move { self.deliver(target, message).await.into_result() })
    }
}

/// Unlike Go, ring requires a public key in PKCS#8. Apple .p8 files and Go's `MarshalPKCS8PrivateKey` include
/// it.
fn parse_key(key_pem: &[u8], rng: &SystemRandom) -> Result<EcdsaKeyPair, PushConfigError> {
    let der = match first_pem_block(key_pem) {
        Some((SectionKind::PrivateKey, der)) => der,
        _ => {
            return Err(PushConfigError::new(
                "apns: signing key must be a PEM PRIVATE KEY (.p8)",
            ));
        }
    };
    let not_pkcs8 = || PushConfigError::new("apns: signing key is not valid PKCS#8");
    match classify_pkcs8(&der) {
        None => Err(not_pkcs8()),
        Some(Pkcs8Key::EcP256 {
            has_public_key: false,
        }) => Err(PushConfigError::new(
            "apns: signing key must include its public key (as Apple's .p8 files do)",
        )),
        Some(Pkcs8Key::EcP256 {
            has_public_key: true,
        }) => EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, rng)
            .map_err(|_| not_pkcs8()),
        Some(Pkcs8Key::Rsa { .. } | Pkcs8Key::OtherSupported) => Err(PushConfigError::new(
            "apns: signing key must be an EC P-256 key",
        )),
    }
}

/// `apnsValidID`: 1-64 ASCII letters or digits.
fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|c| c.is_ascii_alphanumeric())
}

/// `apnsValidTopic`: 1-255 printable ASCII characters without spaces.
fn valid_topic(s: &str) -> bool {
    !s.is_empty() && s.len() <= 255 && s.bytes().all(|c| c > b' ' && c < 0x7f)
}

/// `apnsValidToken`: 1-200 hex characters; anything else can never be valid (and could not be put in a path).
fn valid_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= APNS_MAX_TOKEN && s.bytes().all(|c| c.is_ascii_hexdigit())
}

/// iOS treats time-sensitive needs_you alerts as active without the app entitlement.
fn interruption_level(kind: &str) -> &'static str {
    if kind == PUSH_KIND_NEEDS_YOU {
        "time-sensitive"
    } else {
        "active"
    }
}

#[derive(Serialize)]
struct Alert<'a> {
    title: &'a str,
    body: &'a str,
}

/// `apnsAps`, with Go's `omitempty` fields.
#[derive(Serialize)]
struct Aps<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    alert: Option<Alert<'a>>,
    #[serde(skip_serializing_if = "str::is_empty")]
    sound: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    badge: Option<i64>,
    #[serde(rename = "thread-id", skip_serializing_if = "String::is_empty")]
    thread_id: String,
    #[serde(rename = "interruption-level", skip_serializing_if = "str::is_empty")]
    interruption_level: &'a str,
    /// Lets the app's notification service extension say the fixed text in the phone's language.
    #[serde(rename = "mutable-content", skip_serializing_if = "Option::is_none")]
    mutable_content: Option<u8>,
}

#[derive(Serialize)]
struct SealedAps<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    alert: Option<Alert<'a>>,
    #[serde(rename = "mutable-content", skip_serializing_if = "Option::is_none")]
    mutable_content: Option<u8>,
    #[serde(skip_serializing_if = "str::is_empty")]
    sound: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    badge: Option<i64>,
    #[serde(rename = "content-available", skip_serializing_if = "Option::is_none")]
    content_available: Option<u8>,
}

#[derive(Serialize)]
struct Seal<'a> {
    v: i64,
    kid: &'a str,
    ep: i64,
    seq: i64,
    op: &'a str,
    c: &'a str,
    ct: &'a str,
}

#[derive(Serialize)]
struct SealedPayload<'a> {
    aps: SealedAps<'a>,
    goat_seal: Seal<'a>,
}

/// The extension replaces neutral alerts but cannot hide them. Clears omit the alert, set the badge and wake the
/// app to remove delivered notifications.
fn sealed_payload(m: &PushMessage, e: &SealedEnvelope) -> Result<Vec<u8>, ()> {
    let clear = e.is_clear();
    go_json(&SealedPayload {
        aps: SealedAps {
            alert: (!clear).then_some(Alert {
                title: PUSH_SEALED_TITLE,
                body: PUSH_SEALED_BODY,
            }),
            mutable_content: (!clear).then_some(1),
            sound: if clear { "" } else { "default" },
            badge: m.badge.filter(|_| clear),
            content_available: clear.then_some(1),
        },
        goat_seal: Seal {
            v: e.v,
            kid: &e.kid,
            ep: e.ep,
            seq: e.seq,
            op: &e.op,
            c: &e.collapse_token,
            ct: &e.ct,
        },
    })
    .map_err(|_| ())
}

/// `apnsPayload`.
#[derive(Serialize)]
struct Payload<'a> {
    aps: Aps<'a>,
    v: i64,
    kind: &'a str,
    #[serde(rename = "eventId")]
    event_id: &'a str,
    #[serde(rename = "threadId", skip_serializing_if = "str::is_empty")]
    thread_id: &'a str,
    #[serde(rename = "botId", skip_serializing_if = "str::is_empty")]
    bot_id: &'a str,
    #[serde(rename = "environmentId", skip_serializing_if = "str::is_empty")]
    environment_id: &'a str,
}

/// Dismissals contain only the badge. Alerts group by `<environment>:<thread>` when both exist
/// (`push_apns.go:263-288`).
fn payload(m: &PushMessage) -> Result<Vec<u8>, ()> {
    if let Some(e) = &m.sealed {
        return sealed_payload(m, e);
    }
    let aps = if m.kind == PUSH_KIND_DISMISS {
        Aps {
            alert: None,
            sound: "",
            badge: m.badge,
            thread_id: String::new(),
            interruption_level: "",
            mutable_content: None,
        }
    } else {
        let thread_id = if !m.environment_id.is_empty() && !m.thread_id.is_empty() {
            format!("{}:{}", m.environment_id, m.thread_id)
        } else {
            m.thread_id.clone()
        };
        Aps {
            alert: Some(Alert {
                title: &m.title,
                body: &m.body,
            }),
            sound: "default",
            badge: m.badge,
            thread_id,
            interruption_level: interruption_level(&m.kind),
            mutable_content: Some(1),
        }
    };
    go_json(&Payload {
        aps,
        v: 1,
        kind: &m.kind,
        event_id: &m.event_id,
        thread_id: &m.thread_id,
        bot_id: &m.bot_id,
        environment_id: &m.environment_id,
    })
    .map_err(|_| ())
}
