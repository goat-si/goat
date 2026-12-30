//! Proving who sent a delivery: one function per signature format, each over the exact bytes received.
//!
//! During a rotation's grace every function checks the current secret first and then the previous one.

use goat2_host_kit::primitives::{hex_decode_fixed, hex_encode};
use sha1::Sha1;
use subtle::ConstantTimeEq as _;

use super::request_parts::{
    HMAC_SHA256_TAG_LEN, HeaderLookup, decode_signature_32, lookup_aliased_header,
    lookup_header_ci, validate_timestamp_window,
};
use super::*;

/// Signatures read from one Standard Webhooks header; a rotating sender sends two.
const MAX_SIGNATURES: usize = 16;

type Tag = [u8; HMAC_SHA256_TAG_LEN];

/// Which of an endpoint's secrets proved a delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchedSecret {
    Current,
    /// The one a rotation replaced, inside its grace.
    Previous,
}

/// A delivery whose sender is proven.
pub(super) struct Proof {
    pub(super) matched: MatchedSecret,
    /// Keys over the signed content. Any of them seen before makes the delivery a replay.
    pub(super) replay_keys: Vec<String>,
    /// What was signed. None for a delivery that is not signed.
    pub(super) content: Option<SignedContent>,
    /// A delivery id from inside the signed body.
    pub(super) delivery_id: Option<String>,
}

/// What was signed, whatever secret signed it.
pub(super) struct SignedContent {
    pub(super) key: String,
    /// The sender's time is part of it, so the same content is always the same request.
    pub(super) has_time: bool,
}

pub(super) enum Refusal {
    /// Answered like an address that does not exist.
    Unknown,
    Answered(WebhookIngressVerdict, &'static str),
}

use WebhookIngressVerdict::{
    RejectedInvalidSignature as Invalid, RejectedMissingSignature as Missing,
    RejectedTimestampOutOfWindow as OutOfWindow,
};

const NO_MATCH: Refusal = Refusal::Answered(Invalid, "webhook signature verification failed");

fn refuse<T>(verdict: WebhookIngressVerdict, reason: &'static str) -> Result<T, Refusal> {
    Err(Refusal::Answered(verdict, reason))
}

/// One attempt to verify a delivery.
pub(super) struct Attempt<'a> {
    pub(super) req: &'a InboundWebhookRequest,
    pub(super) endpoint: &'a WebhookEndpoint,
    pub(super) now_ms: u64,
    /// The time signed times are checked against: when a relay received the delivery, else now.
    pub(super) arrived_at_ms: u64,
    /// Counts the attempts that came as far as comparing a secret or a signature.
    pub(super) evaluations: &'a AtomicU64,
}

impl Attempt<'_> {
    pub(super) fn authenticate(&self) -> Result<Proof, Refusal> {
        match self.endpoint.sender {
            Some(WebhookSender::Stripe) => self.stripe(),
            Some(WebhookSender::Linear) => self.linear(),
            Some(WebhookSender::GitLabToken) => self.gitlab_token(),
            Some(WebhookSender::VercelSha1) => self.vercel(),
            None => match self.endpoint.scheme {
                WebhookAuthScheme::StandardWebhooks => self.standard_webhooks(),
                WebhookAuthScheme::BearerOrPathSecret => self.bearer_or_path_secret(),
                _ => self.configured_hmac(),
            },
        }
    }

    /// The value of the endpoint's signature header.
    fn signature_header(&self) -> Result<&str, Refusal> {
        match lookup_header_ci(&self.req.headers, &self.endpoint.config.signature_header) {
            HeaderLookup::Missing => refuse(Missing, "webhook signature header is missing"),
            HeaderLookup::Duplicate => refuse(Invalid, "webhook signature header is ambiguous"),
            HeaderLookup::Single("") => refuse(Missing, "webhook signature header is empty"),
            HeaderLookup::Single(value) => Ok(value),
        }
    }

    fn check_timestamp(&self, raw: &str) -> Result<(), Refusal> {
        let window = self.endpoint.config.replay_window_secs;
        validate_timestamp_window(raw, self.arrived_at_ms, window)
            .map_err(|reason| Refusal::Answered(OutOfWindow, reason))
    }

    /// The first live secret for which matches holds. Counts one evaluation.
    fn find_secret(&self, matches: impl Fn(&WebhookSecret) -> bool) -> Option<MatchedSecret> {
        self.evaluations.fetch_add(1, Ordering::Relaxed);
        self.endpoint
            .live_secrets(self.now_ms)
            .find(|(_, secret)| matches(secret))
            .map(|(which, _)| which)
    }

    /// The HMAC-SHA256 of the parts under every live secret, and which of them the sender sent.
    fn match_tags(
        &self,
        parts: &[&[u8]],
        sent: &[Tag],
    ) -> Result<(MatchedSecret, Vec<Tag>), Refusal> {
        self.evaluations.fetch_add(1, Ordering::Relaxed);
        let mut matched = None;
        let mut tags = Vec::new();
        for (which, secret) in self.endpoint.live_secrets(self.now_ms) {
            let mut mac = crate::hmac_key::hmac_sha256(secret.as_bytes());
            for part in parts {
                mac.update(part);
            }
            let tag: Tag = mac.finalize().into_bytes().into();
            // Every pair is compared, so the time does not tell which one matched.
            let same = sent
                .iter()
                .fold(false, |same, sent| same | bool::from(tag.ct_eq(sent)));
            if same && matched.is_none() {
                matched = Some(which);
            }
            tags.push(tag);
        }
        matched.map(|which| (which, tags)).ok_or(NO_MATCH)
    }

    fn configured_hmac(&self) -> Result<Proof, Refusal> {
        let cfg = &self.endpoint.config;
        let scheme = self.endpoint.scheme;
        let raw = self.signature_header()?;
        let encoded = match cfg.signature_prefix.as_deref() {
            Some(prefix) => match raw.strip_prefix(prefix) {
                Some(rest) => rest,
                None => return refuse(Invalid, "webhook signature prefix mismatch"),
            },
            None => raw,
        };
        let Some(sent) = decode_signature_32(encoded, cfg.encoding) else {
            return refuse(Invalid, "webhook signature encoding or length is invalid");
        };
        let timestamp = match scheme {
            WebhookAuthScheme::Standard | WebhookAuthScheme::Slack => {
                let HeaderLookup::Single(raw) =
                    lookup_header_ci(&self.req.headers, &cfg.timestamp_header)
                else {
                    return refuse(OutOfWindow, "webhook timestamp header missing or ambiguous");
                };
                self.check_timestamp(raw)?;
                Some(raw)
            }
            _ => None,
        };
        let signed_timestamp = timestamp.filter(|_| {
            scheme == WebhookAuthScheme::Slack || self.endpoint.timestamp_in_signed_payload
        });
        let body = self.req.body.as_slice();
        let (matched, tags) = match signed_timestamp {
            Some(ts) if scheme == WebhookAuthScheme::Slack => {
                self.match_tags(&[b"v0:", ts.as_bytes(), b":", body], &[sent])?
            }
            Some(ts) => self.match_tags(&[ts.as_bytes(), b".", body], &[sent])?,
            None => self.match_tags(&[body], &[sent])?,
        };
        Ok(self.proof_of_tags(matched, signed_timestamp, &tags, None))
    }

    fn standard_webhooks(&self) -> Result<Proof, Refusal> {
        let headers = &self.req.headers;
        let id = match lookup_aliased_header(headers, "webhook-id", "svix-id") {
            HeaderLookup::Single(value) if !value.is_empty() => value,
            HeaderLookup::Missing | HeaderLookup::Single(_) => {
                return refuse(Missing, "standard webhooks message id is missing");
            }
            HeaderLookup::Duplicate => {
                return refuse(Invalid, "standard webhooks message id is ambiguous");
            }
        };
        let signature = match lookup_aliased_header(headers, "webhook-signature", "svix-signature")
        {
            HeaderLookup::Single(value) if !value.is_empty() => value,
            HeaderLookup::Missing | HeaderLookup::Single(_) => {
                return refuse(Missing, "standard webhooks signature is missing");
            }
            HeaderLookup::Duplicate => {
                return refuse(Invalid, "standard webhooks signature is ambiguous");
            }
        };
        let timestamp = match lookup_aliased_header(headers, "webhook-timestamp", "svix-timestamp")
        {
            HeaderLookup::Single(value) => value,
            HeaderLookup::Missing => {
                return refuse(OutOfWindow, "webhook timestamp header missing or ambiguous");
            }
            HeaderLookup::Duplicate => {
                return refuse(Invalid, "standard webhooks timestamp is ambiguous");
            }
        };
        self.check_timestamp(timestamp)?;
        let sent: Vec<Tag> = signature
            .split_ascii_whitespace()
            .take(MAX_SIGNATURES)
            .filter_map(|entry| entry.strip_prefix("v1,"))
            .filter_map(|encoded| decode_signature_32(encoded, WebhookSignatureEncoding::Base64))
            .collect();
        let signed: [&[u8]; 5] = [
            id.as_bytes(),
            b".",
            timestamp.as_bytes(),
            b".",
            &self.req.body,
        ];
        let (matched, tags) = self.match_tags(&signed, &sent)?;
        Ok(self.proof_of_tags(matched, Some(timestamp), &tags, Some(id)))
    }

    /// Stripe-Signature is t=<unix>,v1=<hex>[,v1=<hex>]: one v1 per secret while one is being rolled. v0 is a test
    /// signature and never counts. The key is the secret's text as shown, whsec_ included.
    fn stripe(&self) -> Result<Proof, Refusal> {
        let mut timestamp = None;
        let mut sent = Vec::new();
        for item in self.signature_header()?.split(',') {
            match item.trim().split_once('=') {
                Some(("t", value)) if timestamp.is_none() => timestamp = Some(value),
                Some(("t", _)) => return refuse(Invalid, "stripe signature has two timestamps"),
                Some(("v1", value)) => sent.extend(hex_decode_fixed::<HMAC_SHA256_TAG_LEN>(value)),
                _ => {}
            }
        }
        let Some(timestamp) = timestamp else {
            return refuse(OutOfWindow, "stripe signature has no timestamp");
        };
        if sent.is_empty() {
            return refuse(Invalid, "stripe signature has no usable v1 entry");
        }
        self.check_timestamp(timestamp)?;
        let signed: [&[u8]; 3] = [timestamp.as_bytes(), b".", &self.req.body];
        let (matched, _) = self.match_tags(&signed, &sent)?;
        #[derive(serde::Deserialize)]
        struct Event {
            id: String,
        }
        // Every retry has a new timestamp, so only the event id shows that it is the same event.
        let event = serde_json::from_slice::<Event>(&self.req.body).ok();
        let content = self.content_key(Some(timestamp));
        Ok(Proof {
            matched,
            replay_keys: vec![content.clone()],
            content: Some(SignedContent {
                key: content,
                has_time: true,
            }),
            delivery_id: event.map(|e| e.id).filter(|id| {
                id.len() <= MAX_DELIVERY_ID_LEN && id.starts_with("evt_") && id.is_ascii()
            }),
        })
    }

    /// Linear signs the body, which carries its own time. The Linear-Timestamp header is not signed and not read.
    fn linear(&self) -> Result<Proof, Refusal> {
        let Some(sent) = hex_decode_fixed::<HMAC_SHA256_TAG_LEN>(self.signature_header()?) else {
            return refuse(Invalid, "webhook signature encoding or length is invalid");
        };
        let (matched, _) = self.match_tags(&[&self.req.body], &[sent])?;
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Signed {
            webhook_timestamp: u64,
        }
        let Ok(signed) = serde_json::from_slice::<Signed>(&self.req.body) else {
            return refuse(
                OutOfWindow,
                "linear webhookTimestamp is missing or malformed",
            );
        };
        let window_ms = u64::from(self.endpoint.config.replay_window_secs) * 1000;
        if signed.webhook_timestamp.abs_diff(self.arrived_at_ms) > window_ms {
            return refuse(
                OutOfWindow,
                "linear webhookTimestamp is outside the accepted window",
            );
        }
        Ok(self.proof_of_content(matched, true))
    }

    fn vercel(&self) -> Result<Proof, Refusal> {
        let sent = self.signature_header()?.as_bytes();
        if sent.len() != 40 {
            return refuse(Invalid, "webhook signature encoding or length is invalid");
        }
        let matched = self.find_secret(|secret| {
            let Ok(mut mac) = hmac::Hmac::<Sha1>::new_from_slice(secret.as_bytes()) else {
                return false;
            };
            mac.update(&self.req.body);
            let tag = hex_encode(&mac.finalize().into_bytes());
            tag.as_bytes().ct_eq(sent).into()
        });
        Ok(self.proof_of_content(matched.ok_or(NO_MATCH)?, false))
    }

    /// GitLab's older secret token, sent as it is. Its newer signing tokens are Standard Webhooks.
    fn gitlab_token(&self) -> Result<Proof, Refusal> {
        let sent = self.signature_header()?.as_bytes();
        let matched = self.find_secret(|secret| secret.matches(sent));
        Ok(Proof {
            matched: matched.ok_or(Refusal::Answered(Invalid, "gitlab token does not match"))?,
            replay_keys: Vec::new(),
            content: None,
            delivery_id: None,
        })
    }

    /// Every place a sender may put the shared secret; all that are present have to hold the same one.
    fn bearer_or_path_secret(&self) -> Result<Proof, Refusal> {
        let candidate =
            |name: &str, read: fn(&str) -> &str| match lookup_header_ci(&self.req.headers, name) {
                HeaderLookup::Missing => None,
                HeaderLookup::Single(value) => Some(read(value)),
                HeaderLookup::Duplicate => Some(""),
            };
        let sent: Vec<&str> = [
            candidate("x-goat-internal-path-secret", |value| value),
            candidate("authorization", |value| {
                parse_bearer_authorization(value).unwrap_or("")
            }),
            candidate("x-webhook-secret", |value| value),
        ]
        .into_iter()
        .flatten()
        .collect();
        let matched = self.find_secret(|secret| {
            sent.iter().fold(!sent.is_empty(), |all, value| {
                secret.matches(value.as_bytes()) && all
            })
        });
        Ok(Proof {
            matched: matched.ok_or(Refusal::Unknown)?,
            replay_keys: Vec::new(),
            content: None,
            delivery_id: None,
        })
    }

    /// Replay keys that hold every live secret's tag: a sender that signs with both secrets of a rotation is one
    /// delivery whichever signature is left in the header.
    fn proof_of_tags(
        &self,
        matched: MatchedSecret,
        timestamp: Option<&str>,
        tags: &[Tag],
        message_id: Option<&str>,
    ) -> Proof {
        // The timestamp has no dot, so the last one is where the id ends.
        let named = message_id.map(|id| format!("{id}.{}", timestamp.unwrap_or_default()));
        let domain = 32 + self.endpoint.scheme.domain_byte();
        let content = replay_key(domain, named.as_deref().or(timestamp), None, &self.req.body);
        Proof {
            content: Some(SignedContent {
                key: content,
                has_time: timestamp.is_some(),
            }),
            matched,
            replay_keys: tags
                .iter()
                .map(|tag| {
                    let domain = self.endpoint.scheme.domain_byte();
                    replay_key(domain, timestamp, Some(tag), &self.req.body)
                })
                .collect(),
            delivery_id: None,
        }
    }

    fn proof_of_content(&self, matched: MatchedSecret, has_time: bool) -> Proof {
        let content = self.content_key(None);
        Proof {
            matched,
            replay_keys: vec![content.clone()],
            content: Some(SignedContent {
                key: content,
                has_time,
            }),
            delivery_id: None,
        }
    }

    /// A replay key over what was signed, whatever secret signed it.
    fn content_key(&self, timestamp: Option<&str>) -> String {
        let domain = match self.endpoint.sender {
            Some(WebhookSender::Stripe) => 16,
            Some(WebhookSender::Linear) => 17,
            Some(WebhookSender::VercelSha1) => 18,
            Some(WebhookSender::GitLabToken) | None => 19,
        };
        replay_key(domain, timestamp, None, &self.req.body)
    }
}

fn parse_bearer_authorization(raw: &str) -> Option<&str> {
    let (scheme, value) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer")
        || value.is_empty()
        || !value.bytes().all(|b| (0x21..=0x7e).contains(&b))
    {
        return None;
    }
    Some(value)
}

/// Stored replay keys have this form, so it only changes together with them.
fn replay_key(domain: u8, timestamp: Option<&str>, tag: Option<&Tag>, body: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update([domain]);
    match timestamp {
        Some(ts) => {
            hasher.update([1u8]);
            hasher.update((ts.len() as u64).to_le_bytes());
            hasher.update(ts.as_bytes());
        }
        None => hasher.update([0u8]),
    }
    if let Some(tag) = tag {
        hasher.update(tag);
    }
    hasher.update(body);
    format!("sha256:{}", hex_encode(&hasher.finalize()))
}
