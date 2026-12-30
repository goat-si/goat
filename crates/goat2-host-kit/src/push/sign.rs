use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_contracts::sealed_push::{
    SEALED_PUSH_TTL_SEC, SealedPushEnvelope, sealed_notify_message,
};
use rand::RngCore;
use ring::{
    digest,
    signature::{Ed25519KeyPair, KeyPair},
};
use serde::Serialize;

/// Strict opaque identifier grammar for routing metadata (`threadId`, `botId`, `environmentId`).
/// Matches `goat2-thread-store` thread IDs and rejects spaces, path traversal, or display names.
pub fn valid_opaque_id(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && b[0] != b'.'
        && !s.contains("..")
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(c))
}

/// Keeps only a validated opaque routing identifier; invalid values are omitted fail-closed.
pub fn sanitize_opaque_id(value: Option<&str>) -> Option<String> {
    value.filter(|s| valid_opaque_id(s)).map(str::to_owned)
}

pub fn notify_message(
    account_id: &str,
    event_id: &str,
    kind: &str,
    targets: &[String],
    ttl: Option<u32>,
    badge: Option<u32>,
    ts: i64,
) -> Vec<u8> {
    let mut out = b"pen-push/1 notify".to_vec();
    for field in [
        account_id.to_owned(),
        event_id.to_owned(),
        kind.to_owned(),
        targets.join(","),
        ttl.map(|x| x.to_string()).unwrap_or_default(),
        badge.map(|x| x.to_string()).unwrap_or_default(),
        ts.to_string(),
    ] {
        out.push(0);
        out.extend_from_slice(field.as_bytes());
    }
    out
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NotifyOptions {
    pub ttl_sec: Option<u32>,
    pub badge_hint: Option<u32>,
    pub ts_ms: i64,
}

/// Extended signing domain used whenever at least one opaque routing id (`threadId`, `botId`,
/// `environmentId`) is present on `NotifyBody`. Always appends all three fields in fixed order.
pub fn notify_message_v2(
    account_id: &str,
    event_id: &str,
    kind: &str,
    targets: &[String],
    opts: NotifyOptions,
    routing: &NotifyRouting,
) -> Vec<u8> {
    let mut out = b"pen-push/2 notify".to_vec();
    for field in [
        account_id.to_owned(),
        event_id.to_owned(),
        kind.to_owned(),
        targets.join(","),
        opts.ttl_sec.map(|x| x.to_string()).unwrap_or_default(),
        opts.badge_hint.map(|x| x.to_string()).unwrap_or_default(),
        opts.ts_ms.to_string(),
        routing.thread_id.clone().unwrap_or_default(),
        routing.bot_id.clone().unwrap_or_default(),
        routing.environment_id.clone().unwrap_or_default(),
    ] {
        out.push(0);
        out.extend_from_slice(field.as_bytes());
    }
    out
}

pub fn node_id(key: &[u8; 32]) -> String {
    let hash = digest::digest(&digest::SHA256, key);
    let mut out = String::new();
    let mut bits = 0u32;
    let mut count = 0;
    for &byte in &hash.as_ref()[..16] {
        bits = (bits << 8) | u32::from(byte);
        count += 8;
        while count >= 5 {
            count -= 5;
            out.push(b"abcdefghijklmnopqrstuvwxyz234567"[((bits >> count) & 31) as usize] as char);
        }
    }
    if count > 0 {
        out.push(
            b"abcdefghijklmnopqrstuvwxyz234567"[((bits << (5 - count)) & 31) as usize] as char,
        );
    }
    out
}

pub trait PushSigner {
    fn public_key(&self) -> [u8; 32];
    fn sign(&self, msg: &[u8]) -> [u8; 64];
}

pub struct SeedSigner(Ed25519KeyPair);

impl SeedSigner {
    pub fn new(seed: &[u8; 32]) -> Self {
        Self::try_new(seed).expect("32-byte seed")
    }

    pub fn try_new(seed: &[u8; 32]) -> Result<Self, ring::error::KeyRejected> {
        Ed25519KeyPair::from_seed_unchecked(seed).map(Self)
    }
}

impl std::fmt::Debug for SeedSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SeedSigner([REDACTED])")
    }
}

impl PushSigner for SeedSigner {
    fn public_key(&self) -> [u8; 32] {
        self.0
            .public_key()
            .as_ref()
            .try_into()
            .expect("Ed25519 key length")
    }
    fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.0
            .sign(msg)
            .as_ref()
            .try_into()
            .expect("Ed25519 signature length")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PushKind {
    BotReply,
    NeedsYou,
    TurnCompleted,
    TurnFailed,
    /// Silent badge sync after a thread's phone alerts went stale (N-2): no alert copy, never held,
    /// quieted or coalesced by the host gates.
    Dismiss,
}

impl PushKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BotReply => "bot_reply",
            Self::NeedsYou => "needs_you",
            Self::TurnCompleted => "turn_completed",
            Self::TurnFailed => "turn_failed",
            Self::Dismiss => "dismiss",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotifyRouting {
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub environment_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyBody {
    pub account_id: String,
    pub event_id: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_device_ids: Option<Vec<String>>,
    #[serde(rename = "ttlSec", skip_serializing_if = "Option::is_none")]
    pub ttl_sec: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge_hint: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
    #[serde(rename = "tsMs")]
    pub ts_ms: i64,
    pub pub_key: String,
    pub signature: String,
}

pub fn build_notify(
    signer: &impl PushSigner,
    account_id: &str,
    kind: PushKind,
    ttl: Option<u32>,
    badge: Option<u32>,
    ts_ms: i64,
    event_id: &str,
) -> NotifyBody {
    build_notify_with_routing(
        signer,
        account_id,
        kind,
        event_id,
        NotifyOptions {
            ttl_sec: ttl,
            badge_hint: badge,
            ts_ms,
        },
        &NotifyRouting::default(),
        None,
    )
}

/// Signs a notify for the named devices, or for every device of the account without them. Routing ids that are not
/// opaque are left out; without any the older pen-push/1 domain is signed.
pub fn build_notify_with_routing(
    signer: &impl PushSigner,
    account_id: &str,
    kind: PushKind,
    event_id: &str,
    opts: NotifyOptions,
    routing: &NotifyRouting,
    targets: Option<Vec<String>>,
) -> NotifyBody {
    let named = targets.as_deref().unwrap_or_default();
    let clean = NotifyRouting {
        thread_id: sanitize_opaque_id(routing.thread_id.as_deref()),
        bot_id: sanitize_opaque_id(routing.bot_id.as_deref()),
        environment_id: sanitize_opaque_id(routing.environment_id.as_deref()),
    };
    let has_routing =
        clean.thread_id.is_some() || clean.bot_id.is_some() || clean.environment_id.is_some();
    let msg = if has_routing {
        notify_message_v2(account_id, event_id, kind.as_str(), named, opts, &clean)
    } else {
        notify_message(
            account_id,
            event_id,
            kind.as_str(),
            named,
            opts.ttl_sec,
            opts.badge_hint,
            opts.ts_ms,
        )
    };
    NotifyBody {
        account_id: account_id.into(),
        event_id: event_id.into(),
        kind: kind.as_str().into(),
        target_device_ids: targets,
        ttl_sec: opts.ttl_sec,
        badge_hint: opts.badge_hint,
        thread_id: clean.thread_id,
        bot_id: clean.bot_id,
        environment_id: clean.environment_id,
        ts_ms: opts.ts_ms,
        pub_key: URL_SAFE_NO_PAD.encode(signer.public_key()),
        signature: URL_SAFE_NO_PAD.encode(signer.sign(&msg)),
    }
}

/// The body of a sealed notify. It names no kind, thread, bot or environment: the relay learns the devices and carries
/// their envelopes. Without envelopes it only asks which of the account's devices have none.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SealedNotifyBody {
    pub account_id: String,
    pub event_id: String,
    pub sealed_envelopes: Vec<SealedPushEnvelope>,
    /// Devices the relay leaves out of its answer: the host will not ring them with routing ids.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub withheld_device_ids: Vec<String>,
    pub ttl_sec: u32,
    /// Only with clears: the icon badge iOS sets without waking the app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge_hint: Option<u32>,
    pub ts_ms: i64,
    pub pub_key: String,
    pub signature: String,
}

/// Signs a sealed notify under pen-push/3.
pub fn build_sealed_notify(
    signer: &impl PushSigner,
    account_id: &str,
    event_id: &str,
    opts: NotifyOptions,
    withheld_device_ids: Vec<String>,
    sealed_envelopes: Vec<SealedPushEnvelope>,
) -> SealedNotifyBody {
    let ttl_sec = opts.ttl_sec.unwrap_or(SEALED_PUSH_TTL_SEC);
    let msg = sealed_notify_message(
        account_id,
        event_id,
        ttl_sec,
        opts.badge_hint,
        opts.ts_ms,
        &withheld_device_ids,
        &sealed_envelopes,
    );
    SealedNotifyBody {
        account_id: account_id.into(),
        event_id: event_id.into(),
        sealed_envelopes,
        withheld_device_ids,
        ttl_sec,
        badge_hint: opts.badge_hint,
        ts_ms: opts.ts_ms,
        pub_key: URL_SAFE_NO_PAD.encode(signer.public_key()),
        signature: URL_SAFE_NO_PAD.encode(signer.sign(&msg)),
    }
}

pub fn random_event_id() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vectors() {
        assert_eq!(
            notify_message("a", "e", "bot_reply", &[], None, None, 12),
            b"pen-push/1 notify\x00a\x00e\x00bot_reply\x00\x00\x00\x0012"
        );
        assert_eq!(
            notify_message(
                "a",
                "e",
                "needs_you",
                &["x".into(), "y".into()],
                Some(3),
                Some(4),
                -1
            ),
            b"pen-push/1 notify\x00a\x00e\x00needs_you\x00x,y\x003\x004\x00-1"
        );
        assert_eq!(
            notify_message_v2(
                "a",
                "e",
                "bot_reply",
                &[],
                NotifyOptions {
                    ttl_sec: None,
                    badge_hint: Some(2),
                    ts_ms: 12,
                },
                &NotifyRouting {
                    thread_id: Some("thr_1".into()),
                    bot_id: Some("main".into()),
                    environment_id: Some("node1".into()),
                },
            ),
            b"pen-push/2 notify\x00a\x00e\x00bot_reply\x00\x00\x002\x0012\x00thr_1\x00main\x00node1"
        );
        assert_eq!(node_id(&[7; 32]), "joyg7dsohj3rluqb2vz5bkscg4");
    }

    #[test]
    fn event_ids_are_safe() {
        for _ in 0..100 {
            let id = random_event_id();
            assert!(!id.is_empty() && !id.contains(".."));
            assert!(
                id.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
            );
        }
    }

    #[test]
    fn opaque_id_validation_rejects_unsafe_values() {
        assert!(valid_opaque_id("thr_abc123"));
        assert!(valid_opaque_id("joyg7dsohj3rluqb2vz5bkscg4"));
        assert!(valid_opaque_id("bot.main-1"));
        assert!(!valid_opaque_id(""));
        assert!(!valid_opaque_id(".hidden"));
        assert!(!valid_opaque_id("a..b"));
        assert!(!valid_opaque_id("has space"));
        assert!(!valid_opaque_id("slash/id"));
        assert!(!valid_opaque_id("colon:id"));
        assert!(!valid_opaque_id(&"a".repeat(129)));
    }

    #[test]
    fn signature_and_json() {
        let signer = SeedSigner::new(&[7; 32]);
        let body = build_notify(&signer, "a", PushKind::BotReply, None, None, 1, "e");
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, signer.public_key())
            .verify(
                &notify_message("a", "e", "bot_reply", &[], None, None, 1),
                &URL_SAFE_NO_PAD.decode(&body.signature).unwrap(),
            )
            .unwrap();
        let json = serde_json::to_value(body).unwrap();
        let mut keys: Vec<_> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            vec![
                "accountId",
                "eventId",
                "kind",
                "pubKey",
                "signature",
                "tsMs"
            ]
        );
    }

    #[test]
    fn routing_signs_v2_and_drops_invalid_ids_fail_closed() {
        let signer = SeedSigner::new(&[7; 32]);
        let expected_env = node_id(&signer.public_key());
        let routing = NotifyRouting {
            thread_id: Some("thr_123".into()),
            bot_id: Some("bad name with spaces".into()),
            environment_id: Some(expected_env.clone()),
        };
        let opts = NotifyOptions {
            ttl_sec: None,
            badge_hint: Some(3),
            ts_ms: 10,
        };
        let body =
            build_notify_with_routing(&signer, "a", PushKind::NeedsYou, "e", opts, &routing, None);
        assert_eq!(body.thread_id.as_deref(), Some("thr_123"));
        assert_eq!(body.bot_id, None);
        assert_eq!(body.environment_id.as_deref(), Some(expected_env.as_str()));
        assert_eq!(body.badge_hint, Some(3));
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, signer.public_key())
            .verify(
                &notify_message_v2(
                    "a",
                    "e",
                    "needs_you",
                    &[],
                    opts,
                    &NotifyRouting {
                        thread_id: Some("thr_123".into()),
                        bot_id: None,
                        environment_id: Some(expected_env.clone()),
                    },
                ),
                &URL_SAFE_NO_PAD.decode(&body.signature).unwrap(),
            )
            .unwrap();

        // All invalid routing ids fall back to pen-push/1 notify.
        let invalid = NotifyRouting {
            thread_id: Some("bad space".into()),
            bot_id: Some("..".into()),
            environment_id: Some(".dot".into()),
        };
        let fallback = build_notify_with_routing(
            &signer,
            "a",
            PushKind::BotReply,
            "e2",
            NotifyOptions {
                ttl_sec: None,
                badge_hint: None,
                ts_ms: 11,
            },
            &invalid,
            None,
        );
        assert!(fallback.thread_id.is_none());
        assert!(fallback.bot_id.is_none());
        assert!(fallback.environment_id.is_none());
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, signer.public_key())
            .verify(
                &notify_message("a", "e2", "bot_reply", &[], None, None, 11),
                &URL_SAFE_NO_PAD.decode(&fallback.signature).unwrap(),
            )
            .unwrap();
    }
}
