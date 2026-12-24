//! The byte strings phones and hosts sign (domain-separated, NUL-joined, `push_http.go:34-101`), and the notify
//! request body (`PushNotifyRequest`) with Go's encoder and strict decoder.

use goat2_pen_proto::strictjson::{self, Fields, Value};

use crate::extensions::push::sealed::{SealedEnvelope, push_notify_message_v3};

/// `pushMessage`: the domain, then each field preceded by a NUL byte.
fn push_message(domain: &str, fields: &[&str]) -> Vec<u8> {
    let mut b =
        Vec::with_capacity(domain.len() + fields.iter().map(|f| 1 + f.len()).sum::<usize>());
    b.extend_from_slice(domain.as_bytes());
    for f in fields {
        b.push(0);
        b.extend_from_slice(f.as_bytes());
    }
    b
}

/// An optional integer as signed: decimal, or empty when absent.
fn opt(v: Option<i64>) -> String {
    v.map(|n| n.to_string()).unwrap_or_default()
}

/// `PushRegisterMessage`: what a phone signs for `PUT /v1/push/devices/{deviceId}` (identical to
/// `pen/mobile.PushRegisterMessage`).
pub fn push_register_message(
    device_id: &str,
    account_id: &str,
    platform: &str,
    push_token: &str,
    environment: &str,
    ts_ms: i64,
) -> Vec<u8> {
    let ts = ts_ms.to_string();
    push_message(
        "pen-push/1 register",
        &[
            device_id,
            account_id,
            platform,
            push_token,
            environment,
            &ts,
        ],
    )
}

/// `PushUnregisterMessage`: what a phone signs for `DELETE /v1/push/devices/{deviceId}`.
pub fn push_unregister_message(device_id: &str, account_id: &str, ts_ms: i64) -> Vec<u8> {
    push_message(
        "pen-push/1 unregister",
        &[device_id, account_id, &ts_ms.to_string()],
    )
}

/// `PushNotifyMessage`: what a host signs for `POST /v1/push/notify`: the domain "pen-push/1 notify", then the
/// account id, event id, kind, the target device ids joined by "," (empty when absent), ttlSec and badgeHint in
/// decimal (empty when absent) and tsMs, each preceded by a NUL byte.
pub fn push_notify_message(
    account_id: &str,
    event_id: &str,
    kind: &str,
    target_device_ids: &[String],
    ttl_sec: Option<i64>,
    badge_hint: Option<i64>,
    ts_ms: i64,
) -> Vec<u8> {
    let (targets, ttl, badge, ts) = (
        target_device_ids.join(","),
        opt(ttl_sec),
        opt(badge_hint),
        ts_ms.to_string(),
    );
    push_message(
        "pen-push/1 notify",
        &[account_id, event_id, kind, &targets, &ttl, &badge, &ts],
    )
}

/// `PushNotifyMessageV2`: what a host signs when any opaque routing identifier (threadId, botId, environmentId) is
/// present: the domain "pen-push/2 notify", the v1 fields, then threadId, botId and environmentId (empty when
/// absent), each preceded by a NUL byte.
#[allow(clippy::too_many_arguments)] // reason: Go's signature, field for field
pub fn push_notify_message_v2(
    account_id: &str,
    event_id: &str,
    kind: &str,
    target_device_ids: &[String],
    ttl_sec: Option<i64>,
    badge_hint: Option<i64>,
    ts_ms: i64,
    thread_id: &str,
    bot_id: &str,
    environment_id: &str,
) -> Vec<u8> {
    let (targets, ttl, badge, ts) = (
        target_device_ids.join(","),
        opt(ttl_sec),
        opt(badge_hint),
        ts_ms.to_string(),
    );
    push_message(
        "pen-push/2 notify",
        &[
            account_id,
            event_id,
            kind,
            &targets,
            &ttl,
            &badge,
            &ts,
            thread_id,
            bot_id,
            environment_id,
        ],
    )
}

/// The `POST /v1/push/notify` body (`PushNotifyRequest`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PushNotifyRequest {
    pub account_id: String,
    pub event_id: String,
    pub kind: String,
    /// None (absent or null): every device of the account.
    pub target_device_ids: Option<Vec<String>>,
    pub ttl_sec: Option<i64>,
    pub badge_hint: Option<i64>,
    pub thread_id: String,
    pub bot_id: String,
    pub environment_id: String,
    /// Present (even empty) for a sealed notify, which carries no kind, targets or routing ids.
    pub sealed_envelopes: Option<Vec<SealedEnvelope>>,
    /// Sealed notify only: devices the answer leaves out of unsealedDeviceIds.
    pub withheld_device_ids: Option<Vec<String>>,
    pub ts_ms: i64,
    /// The host's Ed25519 public key, base64url.
    pub pub_key: String,
    /// The signature over [`PushNotifyRequest::signed_message`], base64url.
    pub signature: String,
}

const NOTIFY_FIELDS: [&str; 14] = [
    "accountId",
    "eventId",
    "kind",
    "targetDeviceIds",
    "ttlSec",
    "badgeHint",
    "threadId",
    "botId",
    "environmentId",
    "sealedEnvelopes",
    "withheldDeviceIds",
    "tsMs",
    "pubKey",
    "signature",
];

impl PushNotifyRequest {
    /// The bytes the host signs: [`push_notify_message_v2`] when any routing identifier is set, else
    /// [`push_notify_message`] (`push_http.go:453-458`).
    pub fn signed_message(&self) -> Vec<u8> {
        if let Some(envelopes) = &self.sealed_envelopes {
            return push_notify_message_v3(
                &self.account_id,
                &self.event_id,
                self.ttl_sec.unwrap_or_default(),
                self.badge_hint,
                self.ts_ms,
                self.withheld_device_ids.as_deref().unwrap_or_default(),
                envelopes,
            );
        }
        let targets = self.target_device_ids.as_deref().unwrap_or_default();
        if !self.thread_id.is_empty() || !self.bot_id.is_empty() || !self.environment_id.is_empty()
        {
            return push_notify_message_v2(
                &self.account_id,
                &self.event_id,
                &self.kind,
                targets,
                self.ttl_sec,
                self.badge_hint,
                self.ts_ms,
                &self.thread_id,
                &self.bot_id,
                &self.environment_id,
            );
        }
        push_notify_message(
            &self.account_id,
            &self.event_id,
            &self.kind,
            targets,
            self.ttl_sec,
            self.badge_hint,
            self.ts_ms,
        )
    }

    /// Go's `json.Marshal` of the struct (`omitempty` on the targets, ttlSec, badgeHint and the routing ids).
    pub fn to_json(&self) -> Vec<u8> {
        let mut m = vec![
            ("accountId".to_string(), Value::str(&self.account_id)),
            ("eventId".to_string(), Value::str(&self.event_id)),
            ("kind".to_string(), Value::str(&self.kind)),
        ];
        if let Some(t) = self.target_device_ids.as_deref().filter(|t| !t.is_empty()) {
            m.push(("targetDeviceIds".into(), Value::strings(Some(t))));
        }
        if let Some(v) = self.ttl_sec {
            m.push(("ttlSec".into(), Value::int(v)));
        }
        if let Some(v) = self.badge_hint {
            m.push(("badgeHint".into(), Value::int(v)));
        }
        for (k, v) in [
            ("threadId", &self.thread_id),
            ("botId", &self.bot_id),
            ("environmentId", &self.environment_id),
        ] {
            if !v.is_empty() {
                m.push((k.to_string(), Value::str(v)));
            }
        }
        if let Some(envelopes) = &self.sealed_envelopes {
            let list = envelopes.iter().map(SealedEnvelope::to_value).collect();
            m.push(("sealedEnvelopes".into(), Value::Array(list)));
        }
        if let Some(ids) = self.withheld_device_ids.as_ref().filter(|l| !l.is_empty()) {
            m.push(("withheldDeviceIds".into(), Value::strings(Some(ids))));
        }
        m.push(("tsMs".into(), Value::int(self.ts_ms)));
        m.push(("pubKey".into(), Value::str(&self.pub_key)));
        m.push(("signature".into(), Value::str(&self.signature)));
        strictjson::encode(&Value::Object(m))
    }

    /// `strictjson.Unmarshal` into the struct: exact, case-sensitive member names, no unknown or duplicate member,
    /// no trailing data, every member of its Go type.
    pub fn from_json(b: &[u8]) -> Result<Self, strictjson::Error> {
        let v = strictjson::unmarshal_exact(b, &NOTIFY_FIELDS)?;
        let f = Fields::of(&v, &NOTIFY_FIELDS)?;
        Ok(Self {
            account_id: f.string("accountId")?,
            event_id: f.string("eventId")?,
            kind: f.string("kind")?,
            target_device_ids: f.strings("targetDeviceIds")?,
            ttl_sec: f.opt_i64("ttlSec")?,
            badge_hint: f.opt_i64("badgeHint")?,
            thread_id: f.string("threadId")?,
            bot_id: f.string("botId")?,
            environment_id: f.string("environmentId")?,
            sealed_envelopes: f.list("sealedEnvelopes", SealedEnvelope::from_value)?,
            withheld_device_ids: f.strings("withheldDeviceIds")?,
            ts_ms: f.i64("tsMs")?,
            pub_key: f.string("pubKey")?,
            signature: f.string("signature")?,
        })
    }
}

/// The `PUT /v1/push/devices/{deviceId}` body (`pushRegisterBody`). No `Debug`: it holds the device token.
pub(super) struct RegisterBody {
    pub(super) device_id: String,
    pub(super) account_id: String,
    pub(super) platform: String,
    pub(super) push_token: String,
    pub(super) environment: String,
    pub(super) sign_pub: String,
    pub(super) noise_pub: String,
    pub(super) ts: i64,
    pub(super) proof: String,
}

const REGISTER_FIELDS: [&str; 9] = [
    "deviceId",
    "accountId",
    "platform",
    "pushToken",
    "environment",
    "signPub",
    "noisePub",
    "ts",
    "proof",
];

impl RegisterBody {
    /// `strictjson.Unmarshal`.
    pub(super) fn from_json(b: &[u8]) -> Result<Self, strictjson::Error> {
        let v = strictjson::unmarshal_exact(b, &REGISTER_FIELDS)?;
        let f = Fields::of(&v, &REGISTER_FIELDS)?;
        Ok(Self {
            device_id: f.string("deviceId")?,
            account_id: f.string("accountId")?,
            platform: f.string("platform")?,
            push_token: f.string("pushToken")?,
            environment: f.string("environment")?,
            sign_pub: f.string("signPub")?,
            noise_pub: f.string("noisePub")?,
            ts: f.i64("ts")?,
            proof: f.string("proof")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p3d_notify_request_round_trips_through_gos_json() {
        let q = PushNotifyRequest {
            account_id: "a".into(),
            event_id: "e".into(),
            kind: "bot_reply".into(),
            target_device_ids: Some(vec!["d1".into()]),
            ttl_sec: Some(60),
            badge_hint: Some(0),
            thread_id: "t".into(),
            ts_ms: 5,
            pub_key: "k".into(),
            signature: "s".into(),
            ..PushNotifyRequest::default()
        };
        let b = q.to_json();
        assert_eq!(
            String::from_utf8(b.clone()).unwrap(),
            r#"{"accountId":"a","eventId":"e","kind":"bot_reply","targetDeviceIds":["d1"],"ttlSec":60,"badgeHint":0,"threadId":"t","tsMs":5,"pubKey":"k","signature":"s"}"#
        );
        assert_eq!(PushNotifyRequest::from_json(&b).unwrap(), q);
        let bare = PushNotifyRequest {
            target_device_ids: Some(vec![]),
            ..PushNotifyRequest::default()
        };
        assert_eq!(
            String::from_utf8(bare.to_json()).unwrap(),
            r#"{"accountId":"","eventId":"","kind":"","tsMs":0,"pubKey":"","signature":""}"#
        );
        // Strict decoding: case variants, unknown members, wrong types and trailing data are refused.
        for bad in [
            r#"{"AccountId":"a"}"#,
            r#"{"accountId":"a","body":"x"}"#,
            r#"{"ttlSec":"5"}"#,
            r#"{"ttlSec":1.5}"#,
            r#"{"tsMs":1}{}"#,
            r#"{"targetDeviceIds":[1]}"#,
        ] {
            assert!(
                PushNotifyRequest::from_json(bad.as_bytes()).is_err(),
                "{bad}"
            );
        }
        let q =
            PushNotifyRequest::from_json(br#"{"targetDeviceIds":null,"ttlSec":null,"tsMs":-0}"#)
                .unwrap();
        assert_eq!((q.target_device_ids, q.ttl_sec, q.ts_ms), (None, None, 0));
    }
}
