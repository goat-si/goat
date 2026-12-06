use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
    signature::{Ed25519KeyPair, KeyPair},
};
use serde::Serialize;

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
        Self(Ed25519KeyPair::from_seed_unchecked(seed).expect("32-byte seed"))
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushKind {
    BotReply,
    NeedsYou,
}
impl PushKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BotReply => "bot_reply",
            Self::NeedsYou => "needs_you",
        }
    }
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
    let msg = notify_message(account_id, event_id, kind.as_str(), &[], ttl, badge, ts_ms);
    NotifyBody {
        account_id: account_id.into(),
        event_id: event_id.into(),
        kind: kind.as_str().into(),
        target_device_ids: None,
        ttl_sec: ttl,
        badge_hint: badge,
        ts_ms,
        pub_key: URL_SAFE_NO_PAD.encode(signer.public_key()),
        signature: URL_SAFE_NO_PAD.encode(signer.sign(&msg)),
    }
}
pub fn random_event_id() -> String {
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("system randomness unavailable");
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
}
