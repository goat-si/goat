//! Relay HTTP for sleep ingress v2: the phone's signed pull, ACK and post calls to the relay-hosted sealed queue (Go
//! `pen/mobile/sleep_ingress.go` `PullFromRelay`, `PostSealedSleepEnvelope` and `sleep_ingress_ack.go` `AckRelay`), over the crate's
//! HTTPS client. Every request is signed with the phone identity's Ed25519 key over the canonical messages of
//! [super::relay]; redirects are refused, bodies are capped and a [Cancel] (the handle's stop) aborts a call in flight.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hyper::header::{HeaderName, HeaderValue};
use url::Url;

use super::*;
use crate::pen::identity::encode_b64url;
use crate::pen::login::valid_account_id;
use crate::svc::Cancel;
use crate::svc::login::{HttpsError, HttpsRequest, https_request};
use crate::svc::push::{push_base_url, valid_push_device_id};

/// Go `maxSleepPostRespBytes`: the post and ACK answer bound.
pub const MAX_POST_RESPONSE_BYTES: usize = 64 << 10;
/// Go's default when the caller passes no timeout.
pub const DEFAULT_RELAY_TIMEOUT: Duration = Duration::from_millis(15_000);

/// Why a relay call failed. Texts carry the operation and the HTTP status only: never the relay's answer body (it can
/// echo request data), a URL, a header or key material (the `svc/push.rs` rule; Go keeps 512 bytes of the body).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SleepRelayError {
    #[error(transparent)]
    Sleep(#[from] SleepError),
    #[error("sleep ingress: invalid base url")]
    InvalidBaseUrl,
    #[error("sleep ingress: invalid account id")]
    InvalidAccountId,
    #[error("sleep ingress: invalid device id")]
    InvalidDeviceId,
    #[error("sleep ingress: invalid cursor")]
    InvalidCursor,
    #[error("sleep ingress: signing failed")]
    Signing,
    #[error("sleep ingress: relay redirects are refused ({op})")]
    Redirect { op: &'static str },
    #[error("sleep ingress: {op} answered {status}")]
    Answered { op: &'static str, status: u16 },
    #[error("sleep ingress: {op}: {error}")]
    Transport { op: &'static str, error: HttpsError },
    #[error("sleep ingress: malformed {op} response")]
    Malformed { op: &'static str },
}

type RelayResult<T> = std::result::Result<T, SleepRelayError>;

/// A validated relay endpoint for one account and device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayTarget {
    base: Url,
    account: String,
    device: String,
}

impl RelayTarget {
    /// Go `validSleepIngressBaseURL` (no credentials, query or fragment; `https`, or `http` to a loopback host), a
    /// valid account id and a push-style device id.
    pub fn new(base_url: &str, account_id: &str, device_id: &str) -> RelayResult<Self> {
        let parsed = Url::parse(base_url.trim()).map_err(|_| SleepRelayError::InvalidBaseUrl)?;
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(SleepRelayError::InvalidBaseUrl);
        }
        let base = push_base_url(base_url).map_err(|_| SleepRelayError::InvalidBaseUrl)?;
        if !valid_account_id(account_id) {
            return Err(SleepRelayError::InvalidAccountId);
        }
        if !valid_push_device_id(device_id) {
            return Err(SleepRelayError::InvalidDeviceId);
        }
        Ok(Self {
            base,
            account: account_id.to_owned(),
            device: device_id.to_owned(),
        })
    }

    /// The lease binding of `identity` on this target (pull and ACK use the same normalized base).
    pub fn binding(&self, identity: &PenIdentity) -> RelayBinding {
        RelayBinding {
            base: self.base_str().to_owned(),
            account: self.account.clone(),
            device: self.device.clone(),
            identity: identity.sign_pub_b64(),
        }
    }

    fn base_str(&self) -> &str {
        self.base.as_str().trim_end_matches('/')
    }

    fn url(&self, suffix: &str, query: Option<String>) -> Url {
        let mut url = self.base.clone();
        url.set_path(&format!(
            "{}/v1/sleep-ingress/{}{suffix}",
            self.base.path().trim_end_matches('/'),
            self.device
        ));
        url.set_query(query.as_deref());
        url
    }
}

/// The outcome of [pull_from_relay].
#[derive(Debug, Default)]
pub struct RelayPull {
    pub batch: RelayBatch,
    pub next_cursor: String,
    pub has_more: bool,
    /// Items acknowledged by the automatic ACK.
    pub acked: usize,
    /// Why the automatic ACK failed; the items are still returned.
    pub ack_error: Option<String>,
}

/// The outcome of [post_sealed].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayPost {
    pub envelope_id: String,
    pub status_code: u16,
    pub queued_at_ms: i64,
}

fn wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn header(name: &'static str, value: &str) -> RelayResult<(HeaderName, HeaderValue)> {
    let value = HeaderValue::from_str(value).map_err(|_| SleepRelayError::Signing)?;
    Ok((HeaderName::from_static(name), value))
}

fn signed_headers(
    target: &RelayTarget,
    ts: i64,
    sig: &str,
    sign_pub: &str,
) -> RelayResult<Vec<(HeaderName, HeaderValue)>> {
    Ok(vec![
        header("x-pen-account-id", &target.account)?,
        header("x-pen-timestamp", &ts.to_string())?,
        header("x-pen-signature", sig)?,
        header("x-pen-sign-pub", sign_pub)?,
    ])
}

fn sign(identity: &PenIdentity, msg: &[u8]) -> RelayResult<String> {
    identity
        .sign_ed25519(msg)
        .map(|s| encode_b64url(&s))
        .map_err(|_| SleepRelayError::Signing)
}

fn timeout_or_default(timeout: Duration) -> Duration {
    if timeout.is_zero() {
        DEFAULT_RELAY_TIMEOUT
    } else {
        timeout
    }
}

/// One request, aborted with [SleepError::Stopped] when `cancel` fires first.
async fn send(
    op: &'static str,
    req: HttpsRequest<'_>,
    cancel: &Cancel,
) -> RelayResult<crate::svc::login::HttpsResponse> {
    if cancel.is_canceled() {
        return Err(SleepError::Stopped.into());
    }
    tokio::select! {
        biased;
        () = cancel.canceled() => Err(SleepError::Stopped.into()),
        resp = https_request(req) => resp.map_err(|error| SleepRelayError::Transport { op, error }),
    }
}

/// Go `PullFromRelay`: fetch a bounded batch, verify, open and lease it (refused before any request when the queue
/// is stopped or no sender is pinned), and with `auto_ack` acknowledge the delivered items in the same call (an ACK
/// failure keeps the items and is reported in [RelayPull::ack_error]).
// discipline-allow: suppression-reason the pull takes Go PullFromRelay's arguments plus the queue's cancel signal
#[allow(clippy::too_many_arguments)]
pub async fn pull_from_relay(
    queue: &SleepIngressQueue,
    identity: &PenIdentity,
    target: &RelayTarget,
    cursor: &str,
    limit: usize,
    auto_ack: bool,
    timeout: Duration,
    cancel: &Cancel,
) -> RelayResult<RelayPull> {
    if !valid_cursor(cursor) {
        return Err(SleepRelayError::InvalidCursor);
    }
    queue.check_relay_ready()?;
    let limit = queue.effective_pull_limit(limit);
    let ts = wall_ms();
    let sig = sign(
        identity,
        &pull_message(&target.device, &target.account, cursor, limit, ts),
    )?;
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    if !cursor.is_empty() {
        query.append_pair("cursor", cursor);
    }
    query.append_pair("limit", &limit.to_string());
    let url = target.url("", Some(query.finish()));
    let mut headers = signed_headers(target, ts, &sig, &identity.sign_pub_b64())?;
    headers.push((
        hyper::header::ACCEPT,
        HeaderValue::from_static("application/json"),
    ));
    let timeout = timeout_or_default(timeout);
    let resp = send(
        "pull",
        HttpsRequest {
            method: hyper::Method::GET,
            url: &url,
            headers,
            json_body: None,
            cap: MAX_RELAY_RESPONSE_BYTES,
            timeout,
            allow_loopback_http: true,
        },
        cancel,
    )
    .await?;
    if (300..400).contains(&resp.status) {
        return Err(SleepRelayError::Redirect { op: "pull" });
    }
    if !(200..300).contains(&resp.status) {
        return Err(SleepRelayError::Answered {
            op: "pull",
            status: resp.status,
        });
    }
    let parsed = parse_pull_response(&resp.body, limit)?;
    let binding = target.binding(identity);
    let batch = queue.accept_relay_batch(&binding, &parsed.envelopes, wall_ms())?;
    let mut out = RelayPull {
        next_cursor: parsed.next_cursor,
        has_more: parsed.has_more,
        ..RelayPull::default()
    };
    if auto_ack && !batch.items.is_empty() {
        let digests = batch
            .items
            .iter()
            .map(|item| item.digest.as_str())
            .collect::<Vec<_>>()
            .join(",");
        match ack_relay(queue, identity, target, &digests, timeout, cancel).await {
            Ok(_) => out.acked = batch.items.len(),
            Err(SleepRelayError::Sleep(SleepError::Stopped)) => {
                return Err(SleepError::Stopped.into());
            }
            Err(e) => out.ack_error = Some(e.to_string()),
        }
    }
    out.batch = batch;
    Ok(out)
}

/// Go `AckRelay`: acknowledge delivered digests (comma-separated, base64url) of this queue and identity. The batch
/// is checked before anything changes; the leases are consumed only when the relay answers 200 or 204, and any other
/// end (an error answer, a transport failure, a cancel) rolls them back so the items are redelivered. Returns how
/// many digests were sent (0 when all were already consumed).
pub async fn ack_relay(
    queue: &SleepIngressQueue,
    identity: &PenIdentity,
    target: &RelayTarget,
    digest_csv: &str,
    timeout: Duration,
    cancel: &Cancel,
) -> RelayResult<usize> {
    let binding = target.binding(identity);
    let Some(ticket) = queue.begin_ack(&binding, digest_csv, wall_ms())? else {
        return Ok(0);
    };
    let relay_ids = ticket.relay_ids().to_vec();
    let csv = ticket.relay_ids_csv();
    let ts = wall_ms();
    let sig = sign(
        identity,
        &ack_message(&target.device, &target.account, &csv, ts),
    )?;
    let sign_pub = identity.sign_pub_b64();
    #[derive(Serialize)]
    struct Body<'a> {
        #[serde(rename = "accountId")]
        account_id: &'a str,
        #[serde(rename = "deviceId")]
        device_id: &'a str,
        #[serde(rename = "ackIds")]
        ack_ids: &'a [String],
        #[serde(rename = "signPub")]
        sign_pub: &'a str,
        ts: i64,
        proof: &'a str,
    }
    let body = serde_json::to_vec(&Body {
        account_id: &target.account,
        device_id: &target.device,
        ack_ids: &relay_ids,
        sign_pub: &sign_pub,
        ts,
        proof: &sig,
    })
    .map_err(|_| SleepRelayError::Signing)?;
    let url = target.url("/ack", None);
    let resp = send(
        "ack",
        HttpsRequest {
            method: hyper::Method::POST,
            url: &url,
            headers: signed_headers(target, ts, &sig, &sign_pub)?,
            json_body: Some(Zeroizing::new(body)),
            cap: MAX_POST_RESPONSE_BYTES,
            timeout: timeout_or_default(timeout),
            allow_loopback_http: true,
        },
        cancel,
    )
    .await;
    // Dropping the ticket on an early return rolls the leases back.
    let resp = resp?;
    if resp.status == 200 || resp.status == 204 {
        ticket.finish(true, wall_ms())?;
        return Ok(relay_ids.len());
    }
    ticket.finish(false, wall_ms())?;
    if (300..400).contains(&resp.status) {
        return Err(SleepRelayError::Redirect { op: "ack" });
    }
    Err(SleepRelayError::Answered {
        op: "ack",
        status: resp.status,
    })
}

/// Go `PostSealedSleepEnvelope`: submit a sealed envelope to the device's relay queue, signed over its SHA-256.
pub async fn post_sealed(
    identity: &PenIdentity,
    target: &RelayTarget,
    envelope: &[u8],
    timeout: Duration,
    cancel: &Cancel,
) -> RelayResult<RelayPost> {
    if envelope.len() < UNSIGNED_OVERHEAD || envelope.len() > SIGNED_OVERHEAD + HARD_PAYLOAD_CAP {
        return Err(SleepError::Invalid("envelope length out of bounds").into());
    }
    let ts = wall_ms();
    let digest = encode_b64url(&envelope_digest(envelope));
    let sig = sign(
        identity,
        &post_message(&target.device, &target.account, &digest, ts),
    )?;
    let sign_pub = identity.sign_pub_b64();
    #[derive(Serialize)]
    struct Body<'a> {
        #[serde(rename = "accountId")]
        account_id: &'a str,
        #[serde(rename = "deviceId")]
        device_id: &'a str,
        envelope: &'a str,
        #[serde(rename = "signPub")]
        sign_pub: &'a str,
        ts: i64,
        proof: &'a str,
    }
    let encoded = encode_b64url(envelope);
    let body = serde_json::to_vec(&Body {
        account_id: &target.account,
        device_id: &target.device,
        envelope: &encoded,
        sign_pub: &sign_pub,
        ts,
        proof: &sig,
    })
    .map_err(|_| SleepRelayError::Signing)?;
    let url = target.url("", None);
    let resp = send(
        "post",
        HttpsRequest {
            method: hyper::Method::POST,
            url: &url,
            headers: signed_headers(target, ts, &sig, &sign_pub)?,
            json_body: Some(Zeroizing::new(body)),
            cap: MAX_POST_RESPONSE_BYTES,
            timeout: timeout_or_default(timeout),
            allow_loopback_http: true,
        },
        cancel,
    )
    .await?;
    if (300..400).contains(&resp.status) {
        return Err(SleepRelayError::Redirect { op: "post" });
    }
    if !(200..300).contains(&resp.status) {
        return Err(SleepRelayError::Answered {
            op: "post",
            status: resp.status,
        });
    }
    let mut out = RelayPost {
        envelope_id: String::new(),
        status_code: resp.status,
        queued_at_ms: ts,
    };
    let trimmed = resp.body.trim_ascii();
    if !trimmed.is_empty() {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Answer {
            #[serde(default)]
            id: String,
            #[serde(rename = "queuedAtMs", default)]
            queued_at_ms: i64,
        }
        let answer = serde_json::from_slice::<super::super::MapOnly<Answer>>(trimmed)
            .map(|m| m.0)
            .map_err(|_| SleepRelayError::Malformed { op: "post" })?;
        if !answer.id.is_empty() && !valid_envelope_id(&answer.id) {
            return Err(SleepRelayError::Malformed { op: "post" });
        }
        out.envelope_id = answer.id;
        if answer.queued_at_ms > 0 {
            out.queued_at_ms = answer.queued_at_ms;
        }
    }
    Ok(out)
}
