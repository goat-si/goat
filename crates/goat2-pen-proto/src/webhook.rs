//! Public webhook ingress between a Pen relay, a node and its Hub (#6402): the records of one route and one delivery,
//! and the control messages that carry them on the node's uplink.
//!
//! The records are serde mirrors of goat2_contracts::public_webhook. Pen crates take no contracts dependency, so the
//! shapes are kept equal by parsing the contracts crate's own fixture (public_webhook_v1.json) in both crates' tests.
//!
//! Negotiation, so no older peer ever sees the frame type:
//!
//! 1. A relay that serves webhooks sends the text line [CAP] after an uplink authenticates. Older nodes ignore it.
//! 2. A node that saw [CAP] and has a host attached sends [ToRelay::Ready]. The relay answers [ToNode::Welcome] and from
//!    then on may send [ToNode::Deliver].
//! 3. The node acknowledges the uplink's bytes right after each frame of this type, so a small delivery never waits for
//!    the 64 KiB acknowledgement step.
//!
//! Offline delivery and token rotation came later ([PROTOCOL_OFFLINE]), and every shape here refuses fields it does not
//! know, so nothing of them is sent before both ends said they speak it:
//!
//! 1. The host tells its daemon with [HostCommand::hello]. An older daemon ignores the message.
//! 2. The daemon then puts the version in the id of its [ToRelay::Ready]. An older relay only echoes that id.
//! 3. A relay that knows the version answers with an [OfflineOffer] in the Welcome. Without it a host never names an
//!    offline_ttl_secs, a [Request::Rotate] or a [Request::Offline], and a relay never sends a relay_delivery_id to a
//!    link that did not ask for the version.
//!
//! A frame is the uplink's 5-byte header with type [FRAME_WEBHOOK] and a JSON payload. The header's sid is the
//! correlation id: the relay numbers deliveries, the node numbers requests, and each answer repeats the number.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::wire::{HEADER_LEN, MAX_RELAY_MESSAGE};

/// `whpub_` prefix of every opaque token.
pub const TOKEN_PREFIX: &str = "whpub_";
/// Token length: prefix + 43 unpadded base64url characters (32 random bytes).
pub const TOKEN_LEN: usize = 49;
/// Body cap a registration gets when it names none.
pub const DEFAULT_MAX_BODY_BYTES: u32 = 262_144;
/// Largest body cap a registration may name.
pub const MAX_BODY_BYTES: u32 = 10_485_760;
/// `Retry-After` seconds on a retryable `503`.
pub const RETRY_AFTER_SECS: u32 = 5;
/// Longest id a record may carry.
pub const MAX_ID_BYTES: usize = 128;
/// Domain separation tag of the lease-revoked signature (equal to the contracts constant).
pub const LEASE_REVOKED_TAG: &str = "goat2-public-webhook-lease-revoked/v1";
/// Domain separation tag of the bind update signature (equal to the contracts constant).
pub const BIND_UPDATE_TAG: &str = "goat2-public-webhook-bind-update/v1";

/// The version of this protocol with offline delivery and token rotation, as the id of a Ready.
pub const PROTOCOL_OFFLINE: u32 = 2;
/// Longest time a relay may keep a delivery for a Hub that is offline (72 hours).
pub const MAX_OFFLINE_TTL_SECS: u32 = 72 * 3600;
/// Longest time a rotated token may keep working beside the new one.
pub const MAX_ROTATION_GRACE_SECS: u32 = 24 * 3600;

/// True when `token` is `whpub_` + exactly 43 base64url characters.
pub fn is_valid_token(token: &str) -> bool {
    token.len() == TOKEN_LEN
        && token.strip_prefix(TOKEN_PREFIX).is_some_and(|rest| {
            rest.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

/// True for an optional URL secret path segment: 16 to 128 unreserved ASCII characters.
pub fn is_valid_url_secret(value: &str) -> bool {
    (16..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}

/// Canonical webhook `Host`: lowercase DNS name, no trailing dot, no port except an explicit `:443` (dropped).
/// Refuses IP literals, userinfo, other ports and non-DNS characters (same rules as the contracts crate).
pub fn normalize_host(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let name = match raw.rsplit_once(':') {
        Some((name, "443")) => name,
        Some(_) => return None,
        None => raw,
    };
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    if name.is_empty() || name.len() > 253 || !name.contains('.') {
        return None;
    }
    for label in name.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return None;
        }
    }
    if name
        .split('.')
        .all(|l| l.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(name)
}

/// True for an account, node or webhook id a record may carry.
pub fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_BYTES
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

/// One public webhook route (mirror of `PublicWebhookRegistration`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Registration {
    pub account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_custom_domain_host: Option<String>,
    pub normalized_host: String,
    pub opaque_token: String,
    pub webhook_id: String,
    pub hub_node_id: String,
    pub hub_epoch: u64,
    #[serde(default = "default_max_body_bytes")]
    pub max_body_bytes: u32,
    #[serde(default)]
    pub portable: bool,
    #[serde(default)]
    pub hosted_relay_bearer_opt_in: bool,
    /// How long the relay may keep a delivery, encrypted, while the Hub is offline. 0 keeps nothing. Only for a relay
    /// that sent an [OfflineOffer].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub offline_ttl_secs: u32,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // -- serde passes a reference
fn is_zero(value: &u32) -> bool {
    *value == 0
}

fn default_max_body_bytes() -> u32 {
    DEFAULT_MAX_BODY_BYTES
}

impl std::fmt::Debug for Registration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The opaque token is a routing credential: never in logs.
        f.debug_struct("Registration")
            .field("account_id", &self.account_id)
            .field("normalized_host", &self.normalized_host)
            .field("opaque_token", &"<redacted>")
            .field("webhook_id", &self.webhook_id)
            .field("hub_node_id", &self.hub_node_id)
            .field("hub_epoch", &self.hub_epoch)
            .field("portable", &self.portable)
            .finish_non_exhaustive()
    }
}

impl Registration {
    /// Every bound the contracts crate checks. Value-free error name.
    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_id(&self.account_id)
            || !valid_id(&self.webhook_id)
            || !valid_id(&self.hub_node_id)
        {
            return Err("invalid id");
        }
        if !is_valid_token(&self.opaque_token) {
            return Err("invalid token");
        }
        if normalize_host(&self.normalized_host).as_deref() != Some(self.normalized_host.as_str()) {
            return Err("invalid host");
        }
        if let Some(custom) = &self.verified_custom_domain_host
            && normalize_host(custom).as_deref() != Some(self.normalized_host.as_str())
        {
            return Err("invalid host");
        }
        if self.max_body_bytes == 0 || self.max_body_bytes > MAX_BODY_BYTES {
            return Err("invalid body cap");
        }
        if self.hub_epoch == 0 {
            return Err("invalid epoch");
        }
        if self.offline_ttl_secs > MAX_OFFLINE_TTL_SECS {
            return Err("invalid offline ttl");
        }
        Ok(())
    }
}

/// One delivery framed to the Hub (mirror of `PublicWebhookDelivery`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Delivery {
    pub webhook_id: String,
    pub hub_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_secret: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub path: String,
    pub query: String,
    pub body_b64: String,
    pub peer_ip: String,
    pub received_at_ms: u64,
}

impl std::fmt::Debug for Delivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Header values, URL secrets and bodies are sender data: never in logs.
        f.debug_struct("Delivery")
            .field("webhook_id", &self.webhook_id)
            .field("hub_epoch", &self.hub_epoch)
            .field("header_names", &self.headers.keys().collect::<Vec<_>>())
            .field("body_b64_len", &self.body_b64.len())
            .finish_non_exhaustive()
    }
}

/// What the Hub answers for one framed delivery (mirror of `WebhookEdgeAck`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeAck {
    Stored,
    Duplicate,
    Rejected(u16),
    HubOffline,
    HubStoreTimeout,
}

/// Signed lease-revoked proof of an old Hub (mirror of `OldHubWebhookLeaseRevoked`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LeaseRevoked {
    pub hub_epoch: u64,
    pub node_id: String,
    pub revoked_at_ms: u64,
    pub sig: String,
}

impl LeaseRevoked {
    pub fn signing_bytes(&self) -> Vec<u8> {
        format!(
            "{LEASE_REVOKED_TAG}\n{}\n{}\n{}",
            self.hub_epoch, self.node_id, self.revoked_at_ms
        )
        .into_bytes()
    }
}

/// Signed rebinding from a new Hub (mirror of `WebhookBindUpdate`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BindUpdate {
    pub webhook_id: String,
    pub hub_epoch: u64,
    pub hub_node_id: String,
    pub issued_at_ms: u64,
    pub sig: String,
}

impl BindUpdate {
    pub fn signing_bytes(&self) -> Vec<u8> {
        format!(
            "{BIND_UPDATE_TAG}\n{}\n{}\n{}\n{}",
            self.webhook_id, self.hub_epoch, self.hub_node_id, self.issued_at_ms
        )
        .into_bytes()
    }
}

/// The relay's offer of webhook delivery on an authenticated uplink.
pub const CAP: &str = "cap:1:webhook-ingress";
/// The uplink frame type of every message below. MuxFrame::decode still refuses it: only a socket that negotiated it
/// looks for it first.
pub const FRAME_WEBHOOK: u8 = 4;
/// Largest body a route served over an uplink may name: with base64url and the headers it still fits one message.
pub const MAX_UPLINK_BODY_BYTES: u32 = 640 << 10;
/// Largest payload a node may send on a frame of this type (acknowledgements and requests are small).
pub const MAX_TO_RELAY_BYTES: usize = 16 << 10;
/// Requests a node may have unanswered on one uplink.
pub const MAX_PENDING_REQUESTS: usize = 64;

/// Why the Hub answered a retryable 503, when it is more specific than its status. A relay shows only these names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AckReason {
    OutboxFull,
    Migrating,
    Held,
    HubEpochMismatch,
    /// Only for a kept delivery: the Hub no longer knows whether it ran, so it does not run it. This does not change by
    /// asking again.
    MayHaveRun,
}

impl AckReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OutboxFull => "outbox_full",
            Self::Migrating => "migrating",
            Self::Held => "held",
            Self::HubEpochMismatch => "hub_epoch_mismatch",
            Self::MayHaveRun => "may_have_run",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::OutboxFull,
            Self::Migrating,
            Self::Held,
            Self::HubEpochMismatch,
            Self::MayHaveRun,
        ]
        .into_iter()
        .find(|reason| reason.as_str() == name)
    }
}

/// The HTTP statuses a Hub may answer a delivery with. Anything else is not passed on to a sender.
pub fn is_allowed_rejection(status: u16) -> bool {
    matches!(status, 400 | 401 | 404 | 409 | 413 | 429 | 503)
}

/// What a relay keeps for Hubs that are offline. max_ttl_secs is 0 on a relay that keeps nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfflineOffer {
    pub max_ttl_secs: u32,
    /// The most deliveries and bytes one route may have waiting.
    pub route_items: u32,
    pub route_bytes: u64,
}

/// What a relay sends a node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "t",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ToNode {
    /// The answer to Ready: what this relay will accept from this node's Hub.
    Welcome {
        account_id: String,
        /// The host senders use for routes without a custom domain.
        public_host: String,
        max_body_bytes: u32,
        /// Only in the answer to a Ready of [PROTOCOL_OFFLINE].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offline: Option<OfflineOffer>,
    },
    /// The answer to Ready when the uplink's account may not host webhooks here.
    NotEntitled,
    Deliver {
        delivery: Delivery,
        /// Set on a delivery the relay kept while the Hub was offline, and the same each time it is sent again. Its
        /// sender already has a success, so only the Hub can still tell a repeat from a new delivery.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        relay_delivery_id: Option<String>,
    },
    Answer {
        answer: Answer,
    },
}

/// What a node sends a relay for its Hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "t",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ToRelay {
    /// Whether a host is attached to the node and takes deliveries.
    Ready {
        ready: bool,
    },
    Ack {
        ack: EdgeAck,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<AckReason>,
    },
    Request {
        request: Request,
    },
}

/// A Hub's request about its own routes. The relay takes the caller from the authenticated uplink, never from here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Request {
    Register {
        registration: Registration,
    },
    /// Start the ingress hold of a move to the target with the caller's own lease-revoked proof. Only that target may
    /// bind next.
    Hold {
        webhook_id: String,
        target_node_id: String,
        proof: LeaseRevoked,
    },
    /// End the caller's own hold: the move was given up and the binding is active again at the same epoch.
    Release {
        webhook_id: String,
        hub_epoch: u64,
    },
    Binding {
        webhook_id: String,
    },
    PublishBindUpdate {
        update: BindUpdate,
    },
    /// Drop the caller's route, its token and everything kept for it.
    Revoke {
        webhook_id: String,
        hub_epoch: u64,
    },
    /// Replace the token of the caller's route in one step. The registration carries the new token at a higher epoch.
    /// With a grace the old token keeps working that long. Without one it stops at once and what was kept for it is
    /// deleted.
    Rotate {
        registration: Registration,
        #[serde(default)]
        grace_secs: u32,
    },
    /// What the relay keeps for the caller's route now.
    Offline {
        webhook_id: String,
    },
}

/// The relay's answer to a [Request].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "a",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Answer {
    Done,
    Binding {
        hub_epoch: u64,
        hub_node_id: String,
        migrating: bool,
    },
    Offline {
        /// How long a delivery is kept now: the route's own limit or the relay's, whichever is shorter.
        ttl_secs: u32,
        items: u32,
        bytes: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        oldest_received_at_ms: Option<u64>,
    },
    /// No route of the caller's account has this id. Never proof of anything about a move.
    Unknown,
    Refused {
        reason: Refusal,
    },
}

/// Why a relay refused a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Invalid,
    NotEntitled,
    StaleEpoch,
    TokenInUse,
    BadSignature,
    NotMigrating,
    WrongNode,
    WrongAccount,
    Migrating,
    BodyCap,
    TooManyRoutes,
    /// The relay could not save its bindings.
    Storage,
}

/// Whether an uplink message is a frame of this module.
pub fn is_webhook_frame(message: &[u8]) -> bool {
    message.first() == Some(&FRAME_WEBHOOK)
}

/// One frame, or None when it would pass the relay's message limit.
pub fn encode_frame<T: Serialize>(id: u32, message: &T) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(HEADER_LEN + 256);
    out.push(FRAME_WEBHOOK);
    out.extend_from_slice(&id.to_le_bytes());
    serde_json::to_writer(&mut out, message).ok()?;
    (out.len() <= MAX_RELAY_MESSAGE).then_some(out)
}

/// The id and message of a frame; None for a malformed one, which ends the uplink as any protocol error does.
pub fn decode_frame<T: DeserializeOwned>(message: &[u8]) -> Option<(u32, T)> {
    let (header, payload) = message.split_at_checked(HEADER_LEN)?;
    if header[0] != FRAME_WEBHOOK {
        return None;
    }
    let id = u32::from_le_bytes([header[1], header[2], header[3], header[4]]);
    Some((id, serde_json::from_slice(payload).ok()?))
}

/// The daemon control op a host attaches with. After the answer line the connection carries attach messages both ways:
/// a little-endian u32 length and that many bytes of JSON, [HostEvent] to the host and [HostCommand] from it.
pub const ATTACH_OP: &str = "webhook.attach";
/// The daemon's answer line to a host it attached.
pub const ATTACHED_LINE: &[u8] = b"{\"t\":\"webhook.attached\"}\n";
/// Largest attach message: the largest frame and its wrapping.
pub const MAX_ATTACH_BYTES: usize = MAX_RELAY_MESSAGE + (4 << 10);

/// What the daemon tells its attached host. A link is one authenticated uplink to a relay that offers webhooks; its
/// number is never used again after Down.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case", deny_unknown_fields)]
pub enum HostEvent {
    Up { link: u64, relay: String },
    Down { link: u64 },
    Message { link: u64, id: u32, message: ToNode },
}

/// What the attached host sends on a link. The daemon itself says Ready. Link 0 is the daemon ([HostCommand::hello]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostCommand {
    pub link: u64,
    pub id: u32,
    pub message: ToRelay,
}

impl HostCommand {
    /// The host's first message: the protocol version it speaks, as the id of a message to link 0. No uplink ever has
    /// that number, so a daemon from before versions drops the message.
    pub fn hello(version: u32) -> Self {
        HostCommand {
            link: 0,
            id: version,
            message: ToRelay::Ack {
                ack: EdgeAck::Stored,
                reason: None,
            },
        }
    }
}

/// One attach message with its length; None when it is too large.
pub fn encode_attach<T: Serialize>(message: &T) -> Option<Vec<u8>> {
    let mut out = vec![0; 4];
    serde_json::to_writer(&mut out, message).ok()?;
    let len = out.len() - 4;
    if len > MAX_ATTACH_BYTES {
        return None;
    }
    out[..4].copy_from_slice(&u32::try_from(len).ok()?.to_le_bytes());
    Some(out)
}

/// The length an attach message announces; None when no message may be that long.
pub fn attach_len(header: [u8; 4]) -> Option<usize> {
    let len = u32::from_le_bytes(header) as usize;
    (1..=MAX_ATTACH_BYTES).contains(&len).then_some(len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::MuxFrame;

    const FIXTURE: &str = include_str!("../../goat2-contracts/src/public_webhook_v1.json");

    #[derive(Deserialize)]
    struct Fixture {
        registration: Registration,
        delivery: Delivery,
        acks: Vec<EdgeAck>,
    }

    fn fixture() -> Fixture {
        serde_json::from_str(FIXTURE).unwrap()
    }

    #[test]
    fn frames_round_trip_with_the_contracts_shapes() {
        let f = fixture();
        f.registration.validate().unwrap();
        let deliver = ToNode::Deliver {
            delivery: f.delivery,
            relay_delivery_id: None,
        };
        let frame = encode_frame(7, &deliver).unwrap();
        assert!(is_webhook_frame(&frame));
        assert_eq!(decode_frame::<ToNode>(&frame), Some((7, deliver)));
        for ack in f.acks {
            let message = ToRelay::Ack {
                ack,
                reason: Some(AckReason::OutboxFull),
            };
            let frame = encode_frame(u32::MAX, &message).unwrap();
            assert_eq!(decode_frame::<ToRelay>(&frame), Some((u32::MAX, message)));
        }
        let register = ToRelay::Request {
            request: Request::Register {
                registration: f.registration,
            },
        };
        let frame = encode_frame(1, &register).unwrap();
        assert!(frame.len() <= HEADER_LEN + MAX_TO_RELAY_BYTES);
        assert_eq!(decode_frame::<ToRelay>(&frame), Some((1, register)));
    }

    #[test]
    fn the_shared_frame_decoder_still_refuses_the_type() {
        let frame = encode_frame(1, &ToRelay::Ready { ready: true }).unwrap();
        assert!(MuxFrame::decode(&frame).is_err());
    }

    #[test]
    fn malformed_frames_are_refused() {
        let cases: [&[u8]; 6] = [
            b"",
            &[FRAME_WEBHOOK],
            &[FRAME_WEBHOOK, 0, 0, 0, 0],
            &[2, 1, 0, 0, 0, b'{', b'}'],
            b"\x04\x01\x00\x00\x00{\"t\":\"ready\",\"ready\":true,\"more\":1}",
            b"\x04\x01\x00\x00\x00{\"t\":\"other\"}",
        ];
        for case in cases {
            assert_eq!(decode_frame::<ToRelay>(case), None);
        }
    }

    #[test]
    fn the_largest_body_fits_one_message_and_more_is_refused() {
        let mut delivery = fixture().delivery;
        let encoded = |bytes: usize| "A".repeat(bytes.div_ceil(3) * 4);
        delivery.body_b64 = encoded(MAX_UPLINK_BODY_BYTES as usize);
        // The relay's own header limit, all of it in one value that JSON has to escape.
        delivery
            .headers
            .insert("x-long".into(), "\"".repeat(12 << 10));
        assert!(
            encode_frame(
                1,
                &ToNode::Deliver {
                    delivery: delivery.clone(),
                    relay_delivery_id: Some("d".repeat(MAX_ID_BYTES)),
                }
            )
            .is_some()
        );
        delivery.body_b64 = encoded(MAX_RELAY_MESSAGE);
        assert!(
            encode_frame(
                1,
                &ToNode::Deliver {
                    delivery,
                    relay_delivery_id: None
                }
            )
            .is_none()
        );
    }

    #[test]
    fn attach_messages_carry_their_length_and_have_a_limit() {
        let event = HostEvent::Up {
            link: 3,
            relay: "wss://relay.example.com".into(),
        };
        let bytes = encode_attach(&event).unwrap();
        let (header, body) = bytes.split_first_chunk::<4>().unwrap();
        assert_eq!(attach_len(*header), Some(body.len()));
        assert_eq!(serde_json::from_slice::<HostEvent>(body).unwrap(), event);
        assert_eq!(attach_len([0; 4]), None);
        assert_eq!(attach_len([0xff; 4]), None);
        assert!(encode_attach(&"A".repeat(MAX_ATTACH_BYTES)).is_none());
    }

    #[test]
    fn debug_output_holds_no_token_or_sender_data() {
        let mut f = fixture();
        f.delivery.url_secret = Some("url-secret-sentinel".into());
        f.delivery
            .headers
            .insert("authorization".into(), "Bearer header-sentinel".into());
        let shown = format!(
            "{:?} {:?}",
            ToNode::Deliver {
                delivery: f.delivery,
                relay_delivery_id: None
            },
            ToRelay::Request {
                request: Request::Register {
                    registration: f.registration
                }
            }
        );
        assert!(
            !shown.contains("sentinel") && !shown.contains("whpub_"),
            "{shown}"
        );
    }

    /// A peer from before [PROTOCOL_OFFLINE] refuses unknown fields, so a message that uses none of the new ones has to
    /// look exactly as it did.
    #[test]
    fn messages_without_the_new_fields_look_as_before() {
        fn json(message: &impl Serialize) -> String {
            serde_json::to_string(message).unwrap()
        }
        let f = fixture();
        let welcome = ToNode::Welcome {
            account_id: "a".into(),
            public_host: "h.example.com".into(),
            max_body_bytes: 1,
            offline: None,
        };
        assert_eq!(
            json(&welcome),
            r#"{"t":"welcome","accountId":"a","publicHost":"h.example.com","maxBodyBytes":1}"#
        );
        let deliver = ToNode::Deliver {
            delivery: f.delivery,
            relay_delivery_id: None,
        };
        assert!(!json(&deliver).contains("relayDeliveryId"));
        assert!(!json(&f.registration).contains("offlineTtlSecs"));
        // What an older daemon gets as the hello: a well-formed message for a link it does not have.
        assert_eq!(
            json(&HostCommand::hello(PROTOCOL_OFFLINE)),
            r#"{"link":0,"id":2,"message":{"t":"ack","ack":"stored"}}"#
        );
    }

    #[test]
    fn an_offline_ttl_over_72_hours_is_invalid() {
        let mut registration = fixture().registration;
        registration.offline_ttl_secs = MAX_OFFLINE_TTL_SECS;
        registration.validate().unwrap();
        registration.offline_ttl_secs += 1;
        assert_eq!(registration.validate(), Err("invalid offline ttl"));
    }
}
