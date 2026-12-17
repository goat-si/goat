//! Push device registration and the silent badge sync payload (Go `pen/mobile/push.go`,
//! `apps/mobile/modules/goat-pen/go/push.go`, relay `pen/internal/relayserver/push_http.go`).
//!
//! A registration is signed with the phone's Ed25519 key over a canonical byte string and a millisecond timestamp the
//! relay requires to grow per device. The entitlement goes as `Authorization: Bearer` only to an approved relay origin
//! ([`RelayCredentialPolicy`]). Errors keep only the status a relay answered: never its body, the push token or the
//! entitlement. Redirects are refused.

use crate::pen::identity::{PenIdentity, encode_b64url};
use crate::pen::login::valid_account_id;
use crate::svc::login::{HttpsError, HttpsRequest, https_request};
use crate::svc::room::RelayCredentialPolicy;
use hyper::header::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::Duration;
use thiserror::Error;
use url::Url;
use zeroize::Zeroizing;

pub const PUSH_PLATFORM_IOS: &str = "ios";
pub const PUSH_PLATFORM_ANDROID: &str = "android";
pub const PUSH_ENV_PRODUCTION: &str = "production";
pub const PUSH_ENV_SANDBOX: &str = "sandbox";
/// The largest encoded silent badge sync.
pub const MAX_BADGE_SYNC_BYTES: usize = 4096;
/// The largest unread or needs-you count.
pub const MAX_BADGE_COUNT: i64 = 1_000_000;
pub const MAX_PUSH_DEVICE_ID_LEN: usize = 128;
pub const MAX_PUSH_TOKEN_LEN: usize = 512;
/// The largest relay answer read.
pub const MAX_PUSH_RESPONSE_BYTES: usize = 64 << 10;
/// The bound of one push request when the caller gives none (Go: 15 s).
pub const DEFAULT_PUSH_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PushError {
    #[error("push: base url must be https (or http for loopback)")]
    InvalidBaseUrl,
    #[error("push: invalid account id")]
    InvalidAccountId,
    #[error("push: invalid push device id")]
    InvalidDeviceId,
    #[error("push: unsupported push platform")]
    UnsupportedPlatform,
    #[error("push: invalid push token")]
    InvalidToken,
    #[error("push: invalid push environment")]
    InvalidEnvironment,
    #[error("push: the relay is not an approved origin for the entitlement")]
    OriginNotApproved,
    #[error("push: {op} answered {status}")]
    Answered { op: &'static str, status: u16 },
    #[error("push: {op} gateway redirects are refused")]
    Redirect { op: &'static str },
    #[error("push: {op}: {error}")]
    Transport { op: &'static str, error: HttpsError },
}

/// The canonical byte string signed for PUT `/v1/push/devices/{deviceId}`.
pub fn push_register_message(
    device_id: &str,
    account_id: &str,
    platform: &str,
    push_token: &str,
    environment: &str,
    ts_ms: i64,
) -> Vec<u8> {
    let ts = ts_ms.to_string();
    let mut out = b"pen-push/1 register\0".to_vec();
    for (i, part) in [
        device_id,
        account_id,
        platform,
        push_token,
        environment,
        &ts,
    ]
    .iter()
    .enumerate()
    {
        if i > 0 {
            out.push(0);
        }
        out.extend_from_slice(part.as_bytes());
    }
    out
}

/// The canonical byte string signed for DELETE `/v1/push/devices/{deviceId}`.
pub fn push_unregister_message(device_id: &str, account_id: &str, ts_ms: i64) -> Vec<u8> {
    let mut out = b"pen-push/1 unregister\0".to_vec();
    out.extend_from_slice(device_id.as_bytes());
    out.push(0);
    out.extend_from_slice(account_id.as_bytes());
    out.push(0);
    out.extend_from_slice(ts_ms.to_string().as_bytes());
    out
}

/// The next push timestamp after `last` at wall time `now`: `now`, or `last + 1` when `now` is not later (a
/// register and the unregister right after it must not share a millisecond, and a clock that went back must not
/// make a request stale).
pub fn next_push_ts_ms(last: i64, now: i64) -> i64 {
    if now <= last { last + 1 } else { now }
}

static PUSH_CLOCK: Mutex<i64> = Mutex::new(0);

fn push_ts_ms() -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let mut last = PUSH_CLOCK.lock().unwrap_or_else(|e| e.into_inner());
    *last = next_push_ts_ms(*last, now);
    *last
}

/// A push device id: 1 to 128 of `[A-Za-z0-9_.-]`, no `..`.
pub fn valid_push_device_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_PUSH_DEVICE_ID_LEN
        && !id.contains("..")
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

/// Go `validPushBaseURL`: `https`, or `http` to a loopback host; no trailing `/`.
pub fn push_base_url(raw: &str) -> Result<Url, PushError> {
    let url = Url::parse(raw.trim()).map_err(|_| PushError::InvalidBaseUrl)?;
    if url.host_str().is_none_or(str::is_empty) || url.query().is_some() || url.fragment().is_some()
    {
        return Err(PushError::InvalidBaseUrl);
    }
    match url.scheme() {
        "https" => {}
        "http" if crate::svc::login::is_loopback_host(&url) => {}
        _ => return Err(PushError::InvalidBaseUrl),
    }
    Ok(url)
}

fn device_url(base: &Url, device_id: &str) -> Result<Url, PushError> {
    let mut u = base.clone();
    let path = format!(
        "{}/v1/push/devices/{device_id}",
        base.path().trim_end_matches('/')
    );
    u.set_path(&path);
    Ok(u)
}

/// The outcome of a registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushRegistration {
    pub device_id: String,
    pub status_code: u16,
    pub registered: bool,
    pub registered_at_ms: i64,
}

fn bearer(
    base: &Url,
    entitlement: &str,
    policy: &RelayCredentialPolicy,
) -> Result<Option<(HeaderName, HeaderValue)>, PushError> {
    let ent = entitlement.trim();
    if ent.is_empty() {
        return Ok(None);
    }
    if !policy.approves(base) {
        return Err(PushError::OriginNotApproved);
    }
    let value = Zeroizing::new(format!("Bearer {ent}"));
    let mut v = HeaderValue::from_str(&value).map_err(|_| PushError::OriginNotApproved)?;
    v.set_sensitive(true);
    Ok(Some((hyper::header::AUTHORIZATION, v)))
}

fn header(name: &'static str, value: &str) -> (HeaderName, HeaderValue) {
    (
        HeaderName::from_static(name),
        HeaderValue::from_str(value).unwrap_or_else(|_| HeaderValue::from_static("")),
    )
}

/// Register or refresh `device_id` (PUT `/v1/push/devices/{deviceId}`) with an Ed25519-signed body; a non-empty
/// `entitlement` goes as `Authorization: Bearer` to an approved relay origin only.
// discipline-allow: suppression-reason the registration takes Go RegisterPushDeviceWithEntitlement's arguments plus the policy
#[allow(clippy::too_many_arguments)]
pub async fn register_push_device(
    identity: &PenIdentity,
    base_url: &str,
    account_id: &str,
    device_id: &str,
    platform: &str,
    push_token: &str,
    environment: &str,
    entitlement: &str,
    timeout: Duration,
    policy: &RelayCredentialPolicy,
) -> Result<PushRegistration, PushError> {
    let base = push_base_url(base_url)?;
    if !valid_account_id(account_id) {
        return Err(PushError::InvalidAccountId);
    }
    if !valid_push_device_id(device_id) {
        return Err(PushError::InvalidDeviceId);
    }
    if platform != PUSH_PLATFORM_IOS && platform != PUSH_PLATFORM_ANDROID {
        return Err(PushError::UnsupportedPlatform);
    }
    if push_token.is_empty() || push_token.len() > MAX_PUSH_TOKEN_LEN {
        return Err(PushError::InvalidToken);
    }
    let environment = if environment.is_empty() {
        PUSH_ENV_PRODUCTION
    } else {
        environment
    };
    if environment != PUSH_ENV_PRODUCTION && environment != PUSH_ENV_SANDBOX {
        return Err(PushError::InvalidEnvironment);
    }
    let auth = bearer(&base, entitlement, policy)?;
    let ts = push_ts_ms();
    let msg = Zeroizing::new(push_register_message(
        device_id,
        account_id,
        platform,
        push_token,
        environment,
        ts,
    ));
    let sig = encode_b64url(
        &identity
            .sign_ed25519(&msg)
            .map_err(|_| PushError::InvalidToken)?,
    );
    let sign_pub = identity.sign_pub_b64();
    #[derive(Serialize)]
    struct Body<'a> {
        #[serde(rename = "deviceId")]
        device_id: &'a str,
        #[serde(rename = "accountId")]
        account_id: &'a str,
        platform: &'a str,
        #[serde(rename = "pushToken")]
        push_token: &'a str,
        environment: &'a str,
        #[serde(rename = "signPub")]
        sign_pub: &'a str,
        #[serde(rename = "noisePub")]
        noise_pub: &'a str,
        ts: i64,
        proof: &'a str,
    }
    let noise_pub = identity.noise_pub_b64();
    let body = Zeroizing::new(
        serde_json::to_vec(&Body {
            device_id,
            account_id,
            platform,
            push_token,
            environment,
            sign_pub: &sign_pub,
            noise_pub: &noise_pub,
            ts,
            proof: &sig,
        })
        .map_err(|_| PushError::InvalidToken)?,
    );
    let mut headers = vec![
        header("x-pen-timestamp", &ts.to_string()),
        header("x-pen-signature", &sig),
        header("x-pen-sign-pub", &sign_pub),
    ];
    headers.extend(auth);
    let url = device_url(&base, device_id)?;
    let resp = https_request(HttpsRequest {
        method: hyper::Method::PUT,
        url: &url,
        headers,
        json_body: Some(body),
        cap: MAX_PUSH_RESPONSE_BYTES,
        timeout: if timeout.is_zero() {
            DEFAULT_PUSH_TIMEOUT
        } else {
            timeout
        },
        allow_loopback_http: true,
    })
    .await
    .map_err(|error| PushError::Transport {
        op: "register",
        error,
    })?;
    if (300..400).contains(&resp.status) {
        return Err(PushError::Redirect { op: "register" });
    }
    if !(200..300).contains(&resp.status) {
        return Err(PushError::Answered {
            op: "register",
            status: resp.status,
        });
    }
    let mut out = PushRegistration {
        device_id: device_id.to_owned(),
        status_code: resp.status,
        registered: true,
        registered_at_ms: ts,
    };
    if !resp.body.trim_ascii().is_empty() {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(default)]
            registered: bool,
            #[serde(default, rename = "registeredAtMs")]
            registered_at_ms: i64,
        }
        if let Ok(a) = serde_json::from_slice::<Answer>(&resp.body) {
            if a.registered_at_ms > 0 {
                out.registered_at_ms = a.registered_at_ms;
            }
            out.registered = a.registered || resp.status == 201 || resp.status == 204;
        }
    }
    Ok(out)
}

/// Remove `device_id` (DELETE `/v1/push/devices/{deviceId}`), signed like a registration. 200, 204 and 404 (already
/// removed) succeed.
pub async fn unregister_push_device(
    identity: &PenIdentity,
    base_url: &str,
    account_id: &str,
    device_id: &str,
    entitlement: &str,
    timeout: Duration,
    policy: &RelayCredentialPolicy,
) -> Result<(), PushError> {
    let base = push_base_url(base_url)?;
    if !valid_account_id(account_id) {
        return Err(PushError::InvalidAccountId);
    }
    if !valid_push_device_id(device_id) {
        return Err(PushError::InvalidDeviceId);
    }
    let auth = bearer(&base, entitlement, policy)?;
    let ts = push_ts_ms();
    let sig = encode_b64url(
        &identity
            .sign_ed25519(&push_unregister_message(device_id, account_id, ts))
            .map_err(|_| PushError::InvalidDeviceId)?,
    );
    let mut headers = vec![
        header("x-pen-account-id", account_id),
        header("x-pen-timestamp", &ts.to_string()),
        header("x-pen-signature", &sig),
        header("x-pen-sign-pub", &identity.sign_pub_b64()),
    ];
    headers.extend(auth);
    let url = device_url(&base, device_id)?;
    let resp = https_request(HttpsRequest {
        method: hyper::Method::DELETE,
        url: &url,
        headers,
        json_body: None,
        cap: MAX_PUSH_RESPONSE_BYTES,
        timeout: if timeout.is_zero() {
            DEFAULT_PUSH_TIMEOUT
        } else {
            timeout
        },
        allow_loopback_http: true,
    })
    .await
    .map_err(|error| PushError::Transport {
        op: "unregister",
        error,
    })?;
    match resp.status {
        200 | 204 | 404 => Ok(()),
        s if (300..400).contains(&s) => Err(PushError::Redirect { op: "unregister" }),
        s => Err(PushError::Answered {
            op: "unregister",
            status: s,
        }),
    }
}

/// The silent push carrying the unread and needs-you badge counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SilentBadgeSync {
    #[serde(rename = "accountId")]
    pub account_id: String,
    #[serde(rename = "unreadCount")]
    pub unread_count: i64,
    #[serde(rename = "needsYouCount")]
    pub needs_you_count: i64,
    pub seq: i64,
    #[serde(rename = "sentAtMs")]
    pub sent_at_ms: i64,
    pub silent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BadgeSyncError {
    #[error("silent badge sync: payload size out of bounds")]
    Size,
    #[error("silent badge sync: malformed")]
    Malformed,
    #[error("silent badge sync: invalid accountId")]
    AccountId,
    #[error("silent badge sync: unreadCount out of range")]
    Unread,
    #[error("silent badge sync: needsYouCount out of range")]
    NeedsYou,
    #[error("silent badge sync: negative seq")]
    Seq,
    #[error("silent badge sync: sentAtMs must be positive")]
    SentAt,
    #[error("silent badge sync: silent must be true")]
    NotSilent,
}

impl SilentBadgeSync {
    /// A validated silent sync (`silent` true).
    pub fn new(
        account_id: &str,
        unread_count: i64,
        needs_you_count: i64,
        seq: i64,
        sent_at_ms: i64,
    ) -> Result<Self, BadgeSyncError> {
        let b = Self {
            account_id: account_id.to_owned(),
            unread_count,
            needs_you_count,
            seq,
            sent_at_ms,
            silent: true,
        };
        b.validate()?;
        Ok(b)
    }

    pub fn total_count(&self) -> i64 {
        self.unread_count + self.needs_you_count
    }

    pub fn validate(&self) -> Result<(), BadgeSyncError> {
        if !valid_account_id(&self.account_id) {
            return Err(BadgeSyncError::AccountId);
        }
        if !(0..=MAX_BADGE_COUNT).contains(&self.unread_count) {
            return Err(BadgeSyncError::Unread);
        }
        if !(0..=MAX_BADGE_COUNT).contains(&self.needs_you_count) {
            return Err(BadgeSyncError::NeedsYou);
        }
        if self.seq < 0 {
            return Err(BadgeSyncError::Seq);
        }
        if self.sent_at_ms <= 0 {
            return Err(BadgeSyncError::SentAt);
        }
        if !self.silent {
            return Err(BadgeSyncError::NotSilent);
        }
        Ok(())
    }

    /// The canonical JSON (Go `EncodeSilentBadgeSync`), at most 4096 bytes.
    pub fn encode(&self) -> Result<String, BadgeSyncError> {
        self.validate()?;
        let raw = serde_json::to_string(self).map_err(|_| BadgeSyncError::Malformed)?;
        if raw.len() > MAX_BADGE_SYNC_BYTES {
            return Err(BadgeSyncError::Size);
        }
        Ok(raw)
    }

    /// Strictly decode and validate (Go `ParseSilentBadgeSync`): unknown, duplicate or missing-required members and
    /// trailing data are refused.
    pub fn parse(raw: &[u8]) -> Result<Self, BadgeSyncError> {
        if raw.is_empty() || raw.len() > MAX_BADGE_SYNC_BYTES {
            return Err(BadgeSyncError::Size);
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, rename = "accountId")]
            account_id: String,
            #[serde(default, rename = "unreadCount")]
            unread_count: i64,
            #[serde(default, rename = "needsYouCount")]
            needs_you_count: i64,
            #[serde(default)]
            seq: i64,
            #[serde(default, rename = "sentAtMs")]
            sent_at_ms: i64,
            #[serde(default)]
            silent: bool,
        }
        if !crate::svc::pairing::json_object(raw) {
            return Err(BadgeSyncError::Malformed);
        }
        let w: Wire = serde_json::from_slice(raw).map_err(|_| BadgeSyncError::Malformed)?;
        let b = Self {
            account_id: w.account_id,
            unread_count: w.unread_count,
            needs_you_count: w.needs_you_count,
            seq: w.seq,
            sent_at_ms: w.sent_at_ms,
            silent: w.silent,
        };
        b.validate()?;
        Ok(b)
    }
}

#[cfg(test)]
mod tests;
